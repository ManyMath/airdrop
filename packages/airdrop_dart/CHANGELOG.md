# Changelog

## 0.2.0

- **BLE wake advertising (`AirdropTransfer.startBleWakeAdvert`):**
  - Linux: native `org.bluez.LEAdvertisingManager1` / `LEAdvertisement1` over system D-Bus (`dbus-tokio`), advertising connectable peripheral `0x004C` (`0x05` v3) at 100 ms intervals (`BLE-5`).
  - Windows: native WinRT `BluetoothLEAdvertisementPublisher` broadcasting Apple `0x004C` wake beacons (`ADV_NONCONN_IND`).
- **Rootless macOS Bonjour P2P/AWDL discovery (`AirdropTransfer.browseP2p`):**
  - Zero-crate `libSystem` FFI bindings for `DNSServiceBrowse`/`Resolve`/`GetAddrInfo` with `kDNSServiceFlagsIncludeP2P | kDNSServiceFlagsIncludeAWDL`, waking `awdl0` without root privileges on macOS, and browsing `awdl0` on Linux.
- **Full interactive `ASK-3`, URL sharing (`ASK-4`), streaming progress & cancel:**
  - `AirdropReceiver.start(..., autoAccept: false)`, `accept(id)`, `decline(id)`, `eventsStream()`, and rich `AirdropAskFile` metadata.
  - `AirdropTransfer.sendUrls(...)`.
  - `AirdropTransfer.startSendFiles(...)` returning cancellable `AirdropSendTask` with live `poll()` / `progressStream()` and `result`.
  - Added `AirdropTransfer.interfaceLinkLocalIpv6` (`getifaddrs` on Unix) and Windows `if_nametoindex` in `interfaceScopeId`.
- **Rust runtime & scanner upgrades:**
  - Shared process-wide Tokio runtime, CSPRNG `getrandom` service IDs, and event-driven `btleplug` `central.events()` updates.
- **Expanded pure-Dart Continuity TLV suite with correctly decoded Nearby Info status/data flags:**
  - Added `NearbyInfoPayload` (`0x10`), `ProximityPairingPayload` (`0x07`), `NearbyActionPayload` (`0x0F`), `IBeaconPayload` (`0x02`), expanded `ContinuityType`, `BleDevice` getters (`continuityMessages`, `airdropPayload`, `nearbyInfo`), SHA-256 `computeContactHash`/`computeEmailHash`/`computePhoneHash`, `AirdropPayload` match helpers (`isAnonymous`, `matchesEmail`, `matchesPhone`), and pure-Dart `encodeBleAdvertV3` (also usable on Web).

## 0.1.0

- Rebased the native crate (`native/`) onto MIT [`owly-airdrop`](https://crates.io/crates/owly-airdrop) + `btleplug`:
  - Added `AirdropTransfer` (`interfaceScopeId`, `browseMdns`, `discoverPeer`, `sendFiles`, `buildBleAdvertV3`) and `AirdropReceiver` (`start`, `pollEvents`, `stop`) backed by `owly-airdrop`'s `tokio` + `rustls` + `mdns` driver.
  - Updated `AirdropPayload` to parse both legacy v1 (`0x01`) and modern Apple v3 (`0x03`, `0x40` + 3-byte rotating tag) Continuity `0x05` records, plus `normalizeEmail` and `normalizePhone`.
  - Fixed scanner re-entrancy (`startScan`/`stopScan` lifecycle), poison-safe locking, panic-guarded FFI, and non-destructive `getDevices()` snapshots.
- Replaced `airdrop_flutter` + cargokit with Dart build hooks (`hook/build.dart`, `@Native`, `native_toolchain_rust`); Flutter apps depend on `airdrop_dart` directly.

## 0.0.1

- Initial release: BLE scanning and AirDrop discovery with a pluggable backend
  registry.
