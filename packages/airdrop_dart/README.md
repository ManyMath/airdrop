# airdrop_dart

BLE scanning, Apple Continuity parsing, and AirDrop discovery/transfer for Dart and Flutter. Pure Dart with no Flutter dependency, so it works in CLI tools as well as Flutter apps.

The native side (`native/`, crate `airdrop_cli`) combines [btleplug](https://crates.io/crates/btleplug) (cross-platform BLE scanning) and [owly-airdrop](https://crates.io/crates/owly-airdrop) (MIT, `t4t5/owly` — AirDrop TLS/HTTPS `/Discover`, `/Ask`, `/Upload`, DVZip/gzip CPIO extraction, and `_airdrop._tcp` mDNS). A Dart build hook compiles and bundles it whenever you run, test or build, so Flutter apps depend on this package directly without a plugin wrapper.

```dart
import 'package:airdrop_dart/airdrop_dart.dart';

// 1. BLE Continuity discovery (Apple TLV 0x05, v1 & v3)
await Airdrop.startScan();
await Future<void>.delayed(const Duration(seconds: 5));
for (final device in await Airdrop.getDevices()) {
  final payload = AirdropPayload.fromManufacturerData(device.manufacturerData);
  print('${device.name} ${device.rssi} dBm airdrop=${device.isAirdrop} $payload');
}
await Airdrop.stopScan();

// 2. AirDrop Discover / Send / Receive over IPv6 (e.g. awdl0 or loopback)
final scope = AirdropTransfer.interfaceScopeId('awdl0');
final peers = await AirdropTransfer.browseMdns(scopeId: scope);
for (final peer in peers) {
  final info = await AirdropTransfer.discoverPeer(
    address: peer.address,
    scopeId: peer.scopeId,
    port: peer.port,
  );
  print('${info.computerName} (${info.modelName})');
}
```

`Airdrop.backend` picks the FFI backend when the native library is present and falls back to `SilentBackend` (always available, never finds anything) otherwise.

## What it does today

- **BLE discovery (`Airdrop` + `AirdropPayload`):** Scans BLE advertisements through BlueZ/D-Bus (Linux), CoreBluetooth (macOS/iOS), WinRT (Windows), or Android JNI, and parses Apple Continuity `0x05` payloads (both legacy v1 `0x01` and modern v3 `0x03` with rotating 3-byte tag). Also builds v3 adverts via `AirdropTransfer.buildBleAdvertV3`.
- **AirDrop HTTPS / mDNS (`AirdropTransfer` + `AirdropReceiver`):** Powered by `owly-airdrop` (`tokio`, `rustls`/`ring`, `rcgen`), supporting `_airdrop._tcp` mDNS browsing/registration, `/Discover`, `/Ask`, and `/Upload` (files & folders, gzip & DVZip, sandboxed extraction) over IPv6 links such as macOS `awdl0`, Linux `awdl0` (via `owly`), or loopback. Everyone mode only.
- **Link layer note:** On Linux without native AWDL hardware support, `awdl0` must be brought up separately (e.g. via [`owly`](https://github.com/t4t5/owly)). See `HURDLES.md` in the repository root for platform details.
- **Android BLE scanning:** `btleplug` expects its Java helper classes and JNI initialization, which this package does not bundle yet; `Airdrop.startScan()` reports the native error via `ScanException`, while `AirdropTransfer` TLS loopback works.
- **Web:** No native backend; `SilentBackend` is used for scanning and `AirdropTransfer` throws `UnsupportedError`.

## Requirements

- [rustup](https://rustup.rs). On the first build the hook installs the toolchain pinned in `native/rust-toolchain.toml` (Rust 1.94.1) and the target for whatever you are building.
- Dart 3.10 or newer. Flutter 3.38 or newer for Flutter apps.
- Linux: `libdbus-1-dev` (for `btleplug` / BlueZ).
- Android: NDK 27 or newer in the Android SDK.
- Apple: Xcode.

## Building

- `hook/build.dart` runs under `dart run`, `dart test`, `dart build`, and Flutter builds automatically; you never run Cargo manually.
- On Dart 3.13.x a first `dart test` on a fresh clone can occasionally hit a pub shutdown race (`Attempting to send request on closed client`) after the hook completes; rerunning passes.

## Status

Early (0.1.0). The API may change.

## License

MIT. See [LICENSE](LICENSE).
