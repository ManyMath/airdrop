# airdrop_dart

BLE scanning and AirDrop discovery for Dart and Flutter. Pure Dart with no
Flutter dependency, so it works in CLI tools as well as Flutter apps. The
native side is the `airdrop_cli` Rust crate under `native/`, built on
[btleplug](https://crates.io/crates/btleplug); a Dart build hook compiles and
bundles it whenever you run, test or build, so Flutter apps depend on this
package directly. There is no plugin package.

```dart
import 'package:airdrop_dart/airdrop_dart.dart';

await Airdrop.startScan();
await Future<void>.delayed(const Duration(seconds: 5));
for (final device in await Airdrop.getDevices()) {
  print('${device.name} ${device.rssi} dBm airdrop=${device.isAirdrop}');
}
await Airdrop.stopScan();
```

`Airdrop.backend` picks the FFI backend when the native library is present and
falls back to `SilentBackend` (always available, never finds anything)
otherwise. `AirdropBackend` is the contract for registering your own.

## What it does today

The crate scans for BLE advertisements through the platform stack (BlueZ over
D-Bus on Linux, CoreBluetooth on macOS and iOS, WinRT on Windows, the Android
Bluetooth API through JNI) and flags devices whose Apple manufacturer data
carries an AirDrop Continuity record. That is discovery only: no AWDL, no
mDNS, no transfer. `HURDLES.md` at the repository root is the honest account
of what full AirDrop compatibility would take on each platform.

- Linux: needs a running BlueZ with its D-Bus interface. Without it the
  library still loads and `initialize()` throws a `ScanException` carrying the
  native error.
- Android: btleplug expects its Java helper classes and a JNI initialisation
  call that this package does not ship yet, so `initialize()` fails with the
  native error until that lands.
- macOS and iOS: scanning works where the app has Bluetooth permission.
  Advertising as an AirDrop peer is not possible through CoreBluetooth (see
  `HURDLES.md`).
- Web: no native backend; `SilentBackend` is used.

## Requirements

- rustup (<https://rustup.rs>). On the first build the hook runs `rustup` to
  install the toolchain pinned in `native/rust-toolchain.toml` (Rust 1.94.1)
  and the target for whatever you are building. `rustup` must be on `PATH` or
  at `~/.cargo/bin/rustup`.
- Dart 3.10 or newer. Flutter 3.38 or newer for Flutter apps (older Flutter
  does not run build hooks).
- Linux: `libdbus-1` development headers (`libdbus-1-dev` on Debian and
  Ubuntu), which btleplug's BlueZ backend links against.
- Android: NDK 27 or newer in the Android SDK; Flutter picks the newest one it
  finds.
- Apple: Xcode.

## Building

- The hook (`hook/build.dart`) runs under `dart run`, `dart test`,
  `dart build` and Flutter builds, for every target and Android ABI. You never
  run cargo yourself.
- The first build per configuration is a full release cargo build, a few
  seconds on a many-core desktop and a minute or two on a laptop. Each
  configuration (JIT test, AOT, each Flutter target, each Android ABI) has its
  own.
- Artefacts live in the consuming project's
  `.dart_tool/hooks_runner/shared/airdrop_dart/build/<hash>/target`, never
  under `native/target`. Edits under `native/src` rebuild on their own; a
  manifest-only change may not, so delete `.dart_tool/hooks_runner` when in
  doubt.
- There is no `bin/`, so an AOT build of the example is
  `dart build cli -t example/airdrop_example.dart -o build/cli_check`.
- There is no environment variable or API for pointing at a prebuilt library.
  If that need comes back, the supported route is a `hooks.user_defines`
  entry read by the hook; it is not implemented.
- Troubleshooting: on Dart 3.13.2 a first `dart test` on a fresh clone can die
  once in pub resolution (`Bad state: Attempting to send request on closed
  client`) after the hook has already built the crate; a rerun passes.

## Status

Early (0.1.0). The API may change.

## License

MIT. See [LICENSE](LICENSE).
