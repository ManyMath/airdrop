# Changelog

## 0.1.0

- The `airdrop_cli` Rust crate now lives in this package under `native/` and
  is built by a Dart build hook (`hook/build.dart`) on `dart run`, `dart test`,
  `dart build` and in Flutter apps. The `airdrop_flutter` plugin package is
  gone; Flutter apps depend on `airdrop_dart` directly.
- Building needs rustup on the developer machine; the hook installs the
  toolchain and targets pinned in `native/rust-toolchain.toml` on first use.
- The `AIRDROP_CLI_LIB` environment variable, the `NativeLibrary.overridePath`
  hook and the in-repo `target/` search are gone. The library is found through
  the bundled code asset.
- Flutter apps need Flutter 3.38 or newer.
- `airdrop_parse_continuity` is bound, so the tests can reach the library on a
  host without a Bluetooth adapter.

## 0.0.1

- Initial release: BLE scanning and AirDrop discovery with a pluggable backend
  registry.
