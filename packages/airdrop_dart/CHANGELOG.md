# Changelog

## 0.2.2

- Default receivers to interactive consent and bound uploads to 1 GiB, 1,024
  entries, and eight connections unless callers explicitly choose other limits.
- Harden backend/send/receiver lifecycles, validate FFI integer ranges, terminate
  disposed progress streams, and release receiver sockets promptly on stop.
- Bound BLE and mDNS discovery state and reject malformed AirDrop BLE layouts.
- Remove the stale unscoped native-library fallback; prebuilt assets must now be
  explicitly configured or target-scoped.
- Add Android JNI initialization entry points and host-integration guidance.
- Upgrade the Rust cryptography and async dependency graph to clear published
  `crypto-bigint` and Tokio security advisories, with a narrow `p256` API shim
  for the current `owly-airdrop` release.
- Add a bounded native host-to-host integration helper for real IPv6 transfer
  testing between Linux, macOS, and Windows machines.
- Add a bounded AWDL receiver command for physical-device interoperability
  testing.
- Discover native macOS `awdl0` peer routes and repeatedly probe reachable
  receivers' `/Discover` endpoint on port 8770 when they do not publish
  resolvable `_airdrop._tcp`, matching current Owly's DISC-5 fallback.
- Correct the iOS 27.2.1 test interpretation: Network.framework application-
  service logs do not establish a replacement wire protocol; current AirDrop
  still uses AWDL, Bonjour discovery, and the AirDrop HTTPS endpoints.
- Use Owly's repeated mDNS burst schedule for Linux `awdl*` receiver
  registration instead of Avahi's ordinary LAN announcements. A physical
  iPhone 16 Pro on iOS 27.2.1 discovered `DartIntegrationReceiver`, completed
  `/Discover`, `/Ask`, and `/Upload`, and delivered a hash-verified JPEG over
  an MT7612U-backed `awdl0` interface after this change.

## 0.2.1

- **Linux Avahi D-Bus mDNS (`native/src/avahi_linux.rs`):** Registers and browses `_airdrop._tcp` via `org.freedesktop.Avahi` over system D-Bus on Linux, eliminating `:5353` socket contention when `avahi-daemon` is active (falls back to `owly-airdrop` mDNS if Avahi is absent).
- **macOS Bonjour P2P/AWDL registration (`native/src/bonjour_macos.rs`):** Adds `DNSServiceRegister` on the DNS-SD P2P pseudo-interface with `kDNSServiceFlagsIncludeP2P | kDNSServiceFlagsIncludeAWDL` for `AirdropReceiver.start(..., registerMdns: true)` on macOS.
- **Prebuilt native library override (`hook/build.dart`):** Honors `hooks.user_defines.airdrop_dart.prebuilt_lib` and `.dart_tool/prebuilt/<os>_<arch>/` to bundle an existing `libairdrop_cli` shared library without invoking `rustup` or requiring `gcc`/`libdbus-1-dev` (tested on Asahi Linux Fedora Remix ARM64 16 KiB pages). Environment variables are not used because Dart strips them from its semi-hermetic hook environment.
- **Web Bluetooth backend (`WebBleBackend`):** Salvaged from `feat/awdl` (`spikes/web_ble`), wired via `package:web` + `dart:js_interop` using passive `navigator.bluetooth.requestLEScan()` on Chrome behind `#enable-experimental-web-platform-features`, falling back automatically to `SilentBackend` otherwise.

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
