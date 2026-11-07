import 'package:code_assets/code_assets.dart';
import 'package:hooks/hooks.dart';
import 'package:native_toolchain_rust/native_toolchain_rust.dart';

/// Builds the airdrop_cli Rust crate in `native/` for the target being built
/// and bundles it as the code asset that `airdrop_ffi_bindings.dart` binds to.
void main(List<String> args) async {
  await build(args, (input, output) async {
    if (!input.config.buildCodeAssets) return;
    final code = input.config.code;
    await RustBuilder(
      assetName: 'src/backends/native/airdrop_ffi_bindings.dart',
      extraCargoEnvironmentVariables: {
        ..._androidRustflags,
        ..._appleDeploymentTarget(code),
      },
    ).run(input: input, output: output);
  });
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
