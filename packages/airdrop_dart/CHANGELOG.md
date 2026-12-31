# Changelog

## 0.0.2

- **Darwin (`macOS` and `iOS`/`iPadOS`):** Enabled `SO_RECV_ANYIF` (`0x1104`) AWDL socket relaying (`darwin_awdl`), shared `awdl_peers_apple` / `bonjour_apple` P2P discovery and registration, sandbox route-lookup fallback on `iOS`/`iPadOS`, and pre-`CBCentralManager` `CoreFoundation` `Info.plist` validation for `NSBluetoothAlwaysUsageDescription`.
- **Linux Owly integration:** Added `AirdropTransfer.owlyStatus` (`AirdropOwlyStatus`, `AirdropOwlyPeer`), `owlyd` D-Bus state and peer inspection, dynamic AirDrop service-port resolution from AWDL Service Response TLV type 2, merged mDNS + direct AWDL discovery, and ephemeral BLE wake advertising during Linux P2P browsing.
- **Android bridge & OTG support:** Added zero-dependency `AirdropAndroidBridge` framework `BluetoothLeScanner` Continuity scanning (including BLE 5 extended adverts and `0x05` hold across interleaved Continuity frames), connectable `BluetoothLeAdvertiser` AirDrop v3 (`0x004C`, `0x05`) wake advertising, JNI exception/readiness handling, and `UsbManager` permission + detached file-descriptor handoff for external USB OTG radios.
- **Windows networking & userspace AWDL:** Added friendly adapter-name resolution (`ConvertInterfaceAliasToLuid` / `ConvertInterfaceLuidToIndex`) to `interfaceScopeId`, EUI-64-preferring `fe80::/10` lookup in `interfaceLinkLocalIpv6`, `awdl0` P2P browsing in `browseP2p` with ephemeral WinRT BLE wake advertising, and 64-frame AWDL mDNS bursts when registering receivers on userspace `awdl0`.
- **Windows BLE wake advertising:** `AirdropTransfer.startBleWakeAdvert` now waits up to 5 s for Windows to start the advertisement. It throws if Windows refuses, for example because Bluetooth is off, or hasn't started it by then. Before, it reported success as soon as Windows had been asked.
- **Runtime capability probing:** Added 11-stage `AirdropCapabilities.probe` (`AirdropCapabilityReport`, `AirdropCapabilityStage`, `AirdropUsbDongle`) covering Linux (sysfs/BlueZ/`owlyd`), macOS, iOS/iPadOS (`CFBundle` + interface probe), Android (Bionic/JNI/OTG probe), Windows (`CM_DRP_SERVICE` / WinUSB + `awdl0` link-local probe), and Web.
- **Protocol and archive hardening:** Added clean mid-`/Ask` withdrawal handling (`withdrawn`), prompt timeout enforcement, DVZip/gzip archive size/entry limits, path-traversal/symlink/duplicate-entry rejection, and malformed request isolation.
- **Security hardening:** Bound the Web Bluetooth device cache, enforce a native maximum of 1,024 concurrent receiver connections, authenticate Android USB permission callbacks against the requested device and `UsbManager` state, decline oversized file/URL offers before consent or queueing, sanitize and cap peer-controlled display metadata, reject unsafe local identity labels and symlinked send paths, and document AirDrop identity/contact-hash privacy limitations.

## 0.0.1

The first release of `airdrop` brings Apple Continuity discovery and AirDrop
transfer into one Dart and Flutter package. Its public API stays pure Dart;
native Bluetooth, peer-to-peer discovery, TLS, and HTTP support are compiled
and bundled automatically by Dart build hooks.

### Package at a glance

| Area | Included |
|---|---|
| Nearby discovery | Event-driven BLE scanning with pluggable native, Web Bluetooth, and silent fallback backends. |
| Continuity data | Safe TLV decoding for AirDrop, Nearby Info, Proximity Pairing, Nearby Action, iBeacon, and other known Apple message types. |
| Contact matching | Email and phone normalization, truncated SHA-256 contact hashes, legacy AirDrop v1 parsing, modern v3 parsing, and a pure-Dart v3 advertisement encoder. |
| Peer discovery | `_airdrop._tcp` browsing, IPv6 scope and link-local helpers, rootless macOS Bonjour P2P/AWDL discovery, and direct probing of AWDL peers that do not publish resolvable DNS-SD. |
| Sending | Files and URLs through AirDrop's `/Discover`, `/Ask`, and `/Upload` flow, with delivery results, live byte progress, cancellation, and one-shot or streaming APIs. |
| Receiving | TLS receiver and optional mDNS advertisement, structured incoming-request metadata, event streams, explicit accept/decline controls, and saved-file or URL results. |

### Platform support

- **macOS:** CoreBluetooth scanning plus native Bonjour P2P/AWDL browsing and
  registration. The package can activate `awdl0` without root privileges and
  fall back to route-table discovery when an Apple peer is present without a
  resolvable service record.
- **Linux:** BlueZ scanning and connectable AirDrop wake advertisements,
  Avahi-compatible LAN discovery, and Owly-backed AWDL discovery and receiver
  announcements. AWDL receivers use Apple's repeated mDNS burst cadence rather
  than ordinary LAN announcements.
- **Windows:** WinRT scanning and AirDrop wake advertisements, interface-scope
  resolution, and the native transfer API. WinRT wake advertisements are
  non-connectable as required by the platform API.
- **Android and Apple native targets:** Native transfer support is built into
  the package. Android BLE scanning exposes the required JNI bridge; host apps
  must complete the documented platform setup. Apple hosts must provide the
  appropriate Bluetooth usage descriptions and entitlements.
- **Web:** Pure-Dart Continuity parsing is always available. Supported Chromium
  browsers can opt into passive Web Bluetooth scanning; native AirDrop network
  operations report that they are unsupported instead of failing implicitly.

### Safe by default

Receivers require interactive consent unless callers deliberately enable
automatic acceptance. Uploads default to a 1 GiB extracted-size limit, 1,024
archive entries, and eight concurrent connections. Public FFI inputs are range
checked; malformed advertisements are rejected; BLE and mDNS caches are
bounded; and stopping a scan, send, progress stream, or receiver releases its
native resources predictably.

The native runtime uses `owly-airdrop`, `btleplug`, Rustls, and a shared Tokio
runtime. Cryptography and asynchronous dependencies include the available
security updates for this release. Native libraries may be built from source or
supplied explicitly as target-scoped prebuilt assets; the package never falls
back to an ambiguous unscoped binary.
