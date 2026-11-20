# airdrop

BLE scanning and AirDrop discovery for Dart and Flutter, with the research
behind a fuller AirDrop implementation alongside it.

| path | what it is |
|---|---|
| `packages/airdrop_dart` | The Dart package. Pure Dart API, `SilentBackend` fallback, and the `airdrop_cli` Rust crate under `native/`, built by a Dart build hook on `dart run`, `dart test`, `dart build` and Flutter builds. Flutter apps depend on it directly; there is no plugin package. |
| `native/airdrop_protocol` | AirDrop application-layer protocol in Rust (plist models, CPIO, contact hashing, BLE payloads). No FFI, not built by the hook. |
| `spikes/` | Feasibility spikes (protocol, receive path, Linux AWDL, macOS BLE peripheral, Web Bluetooth). Not built by anything. |
| `HURDLES.md` | What full AirDrop compatibility would take on each platform and why. |

## Building

Install rustup; the hook installs the pinned toolchain (Rust 1.94.1) and the
target it needs on first use. Linux also needs `libdbus-1-dev` for btleplug's
BlueZ backend. Then, from `packages/airdrop_dart`:

```
dart test
dart run example/airdrop_example.dart
```

Details, prerequisites per platform and what the crate can and cannot do are
in `packages/airdrop_dart/README.md`.

## License

MIT. See `LICENSE`.
