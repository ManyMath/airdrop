# Changelog

## 0.0.3

### Breaking

- Android: BLE wake advertising moved out of `AirdropAndroidBridge` into
  `com.manymath.bluetooth_flutter.BleAdvertiser`. Copy the new
  `AirdropAndroidBridge.kt` into the app, and either depend on
  `bluetooth_flutter` 0.0.3 or newer or copy `BleAdvertiser.java` too. Without
  both, `AirdropTransfer.startBleWakeAdvert` throws. The bridge no longer has
  `startBleWakeAdvert`, `stopBleWakeAdvert` and `takeBleWakeAdvertError`.
- `AirdropReceiver.start` accepts at most 1,024 for `maxConnections` and 4,096
  for `maxReceiveEntries`, and throws a `RangeError` above that.
- `senderName`, `computerName` and `modelName` can be at most 256 characters
  and can't contain control or bidirectional formatting characters.
  `senderName` and `computerName` can't be empty. Addresses, interface names
  and `saveDir` can't contain NUL.
- One send takes at most 1,024 paths, or 1,024 URLs of up to 8 KiB each and
  64 KiB together. A path that is itself a symlink, or that is neither a
  regular file nor a directory, is refused.
- The receiver declines an offer by itself, also with `autoAccept`, if it
  declares more than `maxReceiveBytes` or `maxReceiveEntries` allow, has more
  than 64 KiB of file metadata, or goes over the URL limits above.
  `eventsStream` reports it as the new kind `requestRejected`, with a `reason`.

### Added

- Windows: `AirdropTransfer.browseP2p` works over the `awdl0` interface that
  `owly-userspace` provides with an MT7612U adapter, and sends a BLE wake
  advertisement while it browses if it can. Before, it always threw on Windows.
  A receiver on that `awdl0` announces itself in AWDL mDNS bursts. Transfers
  between Windows and Linux are tested in both directions. Transfers between
  Windows and Apple devices are untested.
- Windows: `AirdropCapabilities.probe` looks for `awdl0` and its link-local
  address, and reports them in `details` as `awdl0ScopeId`, `awdl0HasLinkLocal`
  and `awdl0LinkLocal`.
- Receiver event kinds `queueOverflow`, when older events were dropped because
  nobody read them, and `eventDropped`, for one event that was too large to
  keep. The queue now holds at most 8 MiB as well as 256 events.
- Android: `AirdropAndroidBridge.isBleAdvertiserInitialized`, and the R8 rules
  that release builds need, in `android/README.md`.

### Changed

- BLE wake advertising on Linux, Windows and Android goes through the
  `bluetooth_core` crate, which is a new native dependency.
- Windows: `AirdropTransfer.startBleWakeAdvert` waits up to 5 s for Windows to
  start the advertisement, and throws if Windows refuses, for example because
  Bluetooth is off, or hasn't started it by then. Before, it reported success
  as soon as Windows had been asked.
- Windows: `interfaceLinkLocalIpv6` prefers the EUI-64 address on `awdl`
  interfaces.
- Names, models, hosts, file names and file types that come from a peer are
  stripped of control and bidirectional formatting characters and cut to 256
  characters (128 for file types). A sender name with nothing left is `null`.
- The Web Bluetooth backend remembers at most 1,024 devices.

### Fixed

- `AirdropCapabilities.probe` no longer calls every 5 GHz USB adapter usable
  for AWDL. On Linux it goes by what `owlyd` says about its hardware, and
  reports `requiresConfiguration` for such an adapter if `owlyd` isn't running.
  On Windows and Android only the MT7612U adapters that `owly-userspace` can
  drive count.
- Android: `requestUsbPermission` ignores permission broadcasts that don't name
  the requested device, and checks the grant with `UsbManager`.
- Android: a JNI reference leaked each time an error was read from the bridge.
- Windows: a malformed USB device ID could abort the capability probe, and the
  buffer for the adapter list could be misaligned.

### Documentation

- The README has a section on security and privacy, among other things on what
  names, contact hashes and AirDrop's TLS certificates don't prove, and it lists
  what Windows needs for `awdl0`.

## 0.0.2

- **Darwin (`macOS` and `iOS`/`iPadOS`):** Enabled `SO_RECV_ANYIF` (`0x1104`) AWDL socket relaying (`darwin_awdl`), shared `awdl_peers_apple` / `bonjour_apple` P2P discovery and registration, sandbox route-lookup fallback on `iOS`/`iPadOS`, and pre-`CBCentralManager` `CoreFoundation` `Info.plist` validation for `NSBluetoothAlwaysUsageDescription`.
- **Linux Owly integration:** Added `AirdropTransfer.owlyStatus` (`AirdropOwlyStatus`, `AirdropOwlyPeer`), `owlyd` D-Bus state and peer inspection, dynamic AirDrop service-port resolution from AWDL Service Response TLV type 2, merged mDNS + direct AWDL discovery, and ephemeral BLE wake advertising during Linux P2P browsing.
- **Android bridge & OTG support:** Added zero-dependency `AirdropAndroidBridge` framework `BluetoothLeScanner` Continuity scanning (including BLE 5 extended adverts and `0x05` hold across interleaved Continuity frames), connectable `BluetoothLeAdvertiser` AirDrop v3 (`0x004C`, `0x05`) wake advertising, JNI exception/readiness handling, and `UsbManager` permission + detached file-descriptor handoff for external USB OTG radios.
- **Windows networking:** Added friendly adapter-name resolution (`ConvertInterfaceAliasToLuid` / `ConvertInterfaceLuidToIndex`) to `interfaceScopeId` and `GetAdaptersAddresses` `fe80::/10` lookup to `interfaceLinkLocalIpv6`.
- **Runtime capability probing:** Added 11-stage `AirdropCapabilities.probe` (`AirdropCapabilityReport`, `AirdropCapabilityStage`, `AirdropUsbDongle`) covering Linux (sysfs/BlueZ/`owlyd`), macOS, iOS/iPadOS (`CFBundle` + interface probe), Android (Bionic/JNI/OTG probe), Windows (`CM_DRP_SERVICE` / WinUSB check), and Web.
- **Protocol and archive hardening:** Added clean mid-`/Ask` withdrawal handling (`withdrawn`), prompt timeout enforcement, DVZip/gzip archive size/entry limits, path-traversal/symlink/duplicate-entry rejection, and malformed request isolation.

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
