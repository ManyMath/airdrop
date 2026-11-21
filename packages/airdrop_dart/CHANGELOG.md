# Changelog

## 0.1.0

- Rebased the native crate (`native/`) onto MIT [`owly-airdrop`](https://crates.io/crates/owly-airdrop) + `btleplug`:
  - Added `AirdropTransfer` (`interfaceScopeId`, `browseMdns`, `discoverPeer`, `sendFiles`, `buildBleAdvertV3`) and `AirdropReceiver` (`start`, `pollEvents`, `stop`) backed by `owly-airdrop`'s `tokio` + `rustls` + `mdns` driver.
  - Updated `AirdropPayload` to parse both legacy v1 (`0x01`) and modern Apple v3 (`0x03`, `0x40` + 3-byte rotating tag) Continuity `0x05` records, plus `normalizeEmail` and `normalizePhone`.
  - Fixed scanner re-entrancy (`startScan`/`stopScan` lifecycle), poison-safe locking, panic-guarded FFI, and non-destructive `getDevices()` snapshots.
- Replaced `airdrop_flutter` + cargokit with Dart build hooks (`hook/build.dart`, `@Native`, `native_toolchain_rust`); Flutter apps depend on `airdrop_dart` directly.

## 0.0.1

- Initial release: BLE scanning and AirDrop discovery with a pluggable backend
  registry.
