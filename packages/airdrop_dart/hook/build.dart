import 'dart:io';

import 'package:code_assets/code_assets.dart';
import 'package:hooks/hooks.dart';
import 'package:native_toolchain_rust/native_toolchain_rust.dart';

/// Builds the airdrop_cli Rust crate in `native/` for the target being built
/// and bundles it as the code asset that `airdrop_ffi_bindings.dart` binds to.
///
/// Prebuilt override lookup order:
/// 1. `user_defines` (`hooks.user_defines.airdrop_dart.prebuilt_lib` in pubspec.yaml)
/// 2. `.dart_tool/prebuilt/<os>_<arch>/<lib>` under the package or workspace root
/// 3. Fallback if Cargo/rustup fails and `.dart_tool/lib/<lib>` exists.
void main(List<String> args) async {
  await build(args, (input, output) async {
    if (!input.config.buildCodeAssets) return;
    final code = input.config.code;
    final libName = code.targetOS.libraryFileName(
      'airdrop_cli',
      DynamicLoadingBundled(),
    );

    final userDefined = input.userDefines.path('prebuilt_lib');
    if (userDefined != null) {
      _emitPrebuilt(input, output, File.fromUri(userDefined));
      return;
    }

    final targetTag = '${code.targetOS.name}_${code.targetArchitecture.name}';
    final scopedPrebuilt = _findRelativeFile(input.packageRoot, [
      '.dart_tool',
      'prebuilt',
      targetTag,
      libName,
    ]);
    if (scopedPrebuilt != null) {
      _emitPrebuilt(input, output, scopedPrebuilt);
      return;
    }

    try {
      await RustBuilder(
        assetName: 'src/backends/native/airdrop_ffi_bindings.dart',
        extraCargoEnvironmentVariables: {
          ..._androidRustflags,
          ..._appleDeploymentTarget(code),
        },
      ).run(input: input, output: output);
    } catch (_) {
      final cachedLib = _findRelativeFile(input.packageRoot, [
        '.dart_tool',
        'lib',
        libName,
      ]);
      if (cachedLib != null) {
        _emitPrebuilt(input, output, cachedLib);
        return;
      }
      rethrow;
    }
  });
}

void _emitPrebuilt(BuildInput input, BuildOutputBuilder output, File file) {
  if (!file.existsSync()) {
    throw StateError('Prebuilt airdrop_cli library not found: ${file.path}');
  }
  final uri = file.absolute.uri;
  output.dependencies.add(uri);
  output.assets.code.add(
    CodeAsset(
      package: input.packageName,
      name: 'src/backends/native/airdrop_ffi_bindings.dart',
      linkMode: DynamicLoadingBundled(),
      file: uri,
    ),
  );
}

File? _findRelativeFile(Uri startUri, List<String> segments) {
  var dir = Directory.fromUri(startUri);
  for (var depth = 0; depth < 3; depth++) {
    final sep = Platform.pathSeparator;
    final candidate = File('${dir.path}$sep${segments.join(sep)}');
    if (candidate.existsSync()) return candidate;
    final parent = dir.parent;
    if (parent.path == dir.path) break;
    dir = parent;
  }
  return null;
}

// Android link flags, passed as per-target cargo env vars so they only apply
// to Android targets. (A `.cargo/config.toml` inside `native/` is not picked
// up: the hook runs cargo from the package root, and cargo discovers config
// from its cwd upward, never from the manifest's directory.)
//
// native_toolchain_rust links every Android target against API 35 with the
// newest NDK on the host, whatever the app's minSdk says
// (GregoryConrad/native_toolchain_rust#113). From NDK r28 on, lld then packs
// relative relocations as DT_ANDROID_RELR, which the dynamic loader on devices
// below API 28 cannot read, so the library fails to load there.
// --pack-dyn-relocs=none keeps plain relocations that every API level accepts.
// -z max-page-size=16384 keeps the 64-bit libraries 16 KB page aligned, which
// Android 15 devices need and Play requires; NDK r28 and newer do this by
// default, older NDKs do not (GregoryConrad/native_toolchain_rust#116).
const _noRelr = '-C link-arg=-Wl,--pack-dyn-relocs=none';
const _pages16k = '-C link-arg=-Wl,-z,max-page-size=16384';
const _androidRustflags = {
  'CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS': '$_noRelr $_pages16k',
  'CARGO_TARGET_X86_64_LINUX_ANDROID_RUSTFLAGS': '$_noRelr $_pages16k',
  'CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_RUSTFLAGS': _noRelr,
};

/// native_toolchain_rust sets no Apple deployment target, so C code compiled
/// through the `cc` crate targets the SDK default while rustc links for its
/// own minimum; on iOS that breaks the link (`___chkstk_darwin`). Hand both
/// sides the app's deployment version.
Map<String, String> _appleDeploymentTarget(CodeConfig code) =>
    switch (code.targetOS) {
      OS.iOS => {
        'IPHONEOS_DEPLOYMENT_TARGET': _dotted(code.iOS.deploymentVersion),
      },
      OS.macOS => {
        'MACOSX_DEPLOYMENT_TARGET': _dotted(code.macOS.deploymentVersion),
      },
      _ => const <String, String>{},
    };

String _dotted(AppleVersion v) => '${v.major}.${v.minor}';
