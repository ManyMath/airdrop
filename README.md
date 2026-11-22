# airdrop

Cross-platform Dart/Flutter AirDrop & BLE Continuity SDK (`packages/airdrop_dart`), rebased onto MIT [`owly-airdrop`](https://crates.io/crates/owly-airdrop) (`t4t5/owly`) + `btleplug` via Dart build hooks.

| Path | What it is |
|---|---|
| [`packages/airdrop_dart`](packages/airdrop_dart) | Pure Dart + Flutter SDK (`pub.dev` target `airdrop_dart`): BLE Continuity v1+v3 scanning & parsing, plus `owly-airdrop` mDNS browse, `/Discover`, `/Ask`, `/Upload`, and TLS receiver over FFI (`hook/build.dart`). |
| [`HURDLES.md`](HURDLES.md) | Technical hurdles for full AirDrop compatibility across platforms. |
| [`spikes/`](spikes) | Historical feasibility spikes (kept for reference, not built). |

## Building & Testing

Install [rustup](https://rustup.rs); the build hook installs Rust `1.94.1` and target toolchains automatically. On Linux, `libdbus-1-dev` is required for BlueZ.

```bash
cd packages/airdrop_dart
dart test
dart run example/airdrop_example.dart
```

Rust crate tests directly:

```bash
cargo test --manifest-path packages/airdrop_dart/native/Cargo.toml
```

To exercise the prebuilt-library path while proving the hook never invokes
`rustup`:

```bash
DART_BIN=/path/to/dart tool/test-prebuilt-no-rustup.sh \
  /path/to/libairdrop_cli.so
```

## License

MIT. See [`LICENSE`](LICENSE).
