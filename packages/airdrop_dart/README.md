# airdrop_dart

BLE scanning, Apple Continuity parsing, BLE wake advertising, Bonjour P2P/AWDL discovery, and AirDrop discovery/transfer for Dart and Flutter. Pure Dart with no Flutter dependency, so it works in CLI tools as well as Flutter apps.

The native side (`native/`, crate `airdrop_cli`) combines [btleplug](https://crates.io/crates/btleplug) (cross-platform BLE scanning), [owly-airdrop](https://crates.io/crates/owly-airdrop) (MIT, `t4t5/owly` — AirDrop TLS/HTTPS `/Discover`, `/Ask`, `/Upload`, DVZip/gzip CPIO extraction, and `_airdrop._tcp` mDNS), Linux BlueZ D-Bus / Windows WinRT BLE wake advertising, and macOS `libSystem` Bonjour P2P/AWDL discovery. A Dart build hook compiles and bundles it whenever you run, test, or build, so Flutter apps depend on this package directly without a plugin wrapper.

```dart
import 'package:airdrop_dart/airdrop_dart.dart';

// 1. BLE Continuity discovery (Apple TLV 0x02, 0x05, 0x07, 0x0F, 0x10)
await Airdrop.startScan();
await Future<void>.delayed(const Duration(seconds: 5));
for (final device in await Airdrop.getDevices()) {
  print('${device.name} ${device.rssi} dBm airdrop=${device.airdropPayload}');
}
await Airdrop.stopScan();

// 2. Wake nearby Apple devices (Linux BlueZ / Windows WinRT) & browse P2P/AWDL
final adv = await AirdropTransfer.startBleWakeAdvert(tag: Uint8List.fromList([0x4d, 0x4d, 0x01]));
final peers = await AirdropTransfer.browseP2p();
await adv.stop();

// 3. Interactive ASK-3 receiver & streaming progress file transfer
final recv = await AirdropReceiver.start(
  bindAddress: '::1',
  saveDir: '/tmp/inbox',
  autoAccept: false,
);
```

`Airdrop.backend` picks the FFI backend when the native library is present and falls back to `SilentBackend` (always available, never finds anything) otherwise.

## What it does today

- **Event-driven BLE discovery (`Airdrop` + `ContinuityMessage` + `BleDevice`):** Subscribes to `btleplug` `central.events()` across BlueZ/D-Bus (Linux), CoreBluetooth (macOS/iOS), WinRT (Windows), and Android JNI, and decodes Apple Continuity records (`AirDrop` v1/v3 `0x05`, `Nearby Info` `0x10`, `Proximity Pairing` `0x07`, `Nearby Action` `0x0F`, `iBeacon` `0x02`) plus SHA-256 contact hash matching (`computeEmailHash`, `computePhoneHash`, `matchesEmail`, `matchesPhone`).
- **BLE wake advertising (`AirdropTransfer.startBleWakeAdvert`):** Broadcasts Apple `0x004C` AirDrop v3 wake beacons natively on Linux (BlueZ `org.bluez.LEAdvertisingManager1`, connectable peripheral at 100 ms intervals per `BLE-5`) and Windows (WinRT `BluetoothLEAdvertisementPublisher`; note WinRT restricts advertisements to non-connectable `ADV_NONCONN_IND`).
- **Rootless macOS P2P/AWDL discovery (`AirdropTransfer.browseP2p`):** Binds directly to macOS `libSystem` (`DNSServiceBrowse`/`Resolve`/`GetAddrInfo`) with `kDNSServiceFlagsIncludeP2P | kDNSServiceFlagsIncludeAWDL`, activating `awdl0` without root privileges; browses `awdl0` on Linux.
- **AirDrop HTTPS / mDNS (`AirdropTransfer` + `AirdropReceiver`):** Supports interactive `ASK-3` accept/decline (`autoAccept: false`, `accept(id)`, `decline(id)`, `eventsStream`), URL sharing (`sendUrls`), cancellable streaming progress file sends (`startSendFiles` -> `AirdropSendTask`), `interfaceScopeId` (Unix & Windows), and `interfaceLinkLocalIpv6`.
- **Web:** Uses `SilentBackend` for BLE scanning while exposing full pure-Dart Continuity decoding and `buildBleAdvertV3`/`encodeBleAdvertV3`; native `AirdropTransfer` network operations throw `UnsupportedError`.

## Requirements

- [rustup](https://rustup.rs). On the first build the hook installs the toolchain pinned in `native/rust-toolchain.toml` (Rust 1.94.1) and the target for whatever you are building.
- Dart 3.10 or newer. Flutter 3.38 or newer for Flutter apps.
- Linux: `libdbus-1-dev` (for `btleplug` and BlueZ D-Bus advertising).
- Android: NDK 27 or newer in the Android SDK.
- Apple: Xcode.

## Building

- `hook/build.dart` runs under `dart run`, `dart test`, `dart build`, and Flutter builds automatically; you never run Cargo manually.
- On Dart 3.13.x a first `dart test` on a fresh clone can occasionally hit a pub shutdown race (`Attempting to send request on closed client`) after the hook completes; rerunning passes.

## License

MIT. See [LICENSE](LICENSE).
