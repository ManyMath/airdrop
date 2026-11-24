# Changelog

## 0.0.1

The first release of `airdrop_dart` brings Apple Continuity discovery and
AirDrop transfer into one Dart and Flutter package. Its public API stays pure
Dart; native Bluetooth, peer-to-peer discovery, TLS, and HTTP support are
compiled and bundled automatically by Dart build hooks.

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

### Interoperability

The release includes loopback coverage and bounded host-to-host tooling for
Linux, macOS, and Windows. Physical-device testing also verified a complete
iPhone-to-Linux transfer over an Owly-provided `awdl0`: the phone discovered
the Dart receiver and completed `/Discover`, `/Ask`, and `/Upload`, delivering
a hash-verified JPEG.

One Apple-platform boundary remains: public macOS CoreBluetooth APIs strip the
custom Apple manufacturer data needed to wake an idle iPhone. Bonjour and
direct AWDL discovery can find an already-awake peer, but a standalone Dart
process cannot supply that private wake behavior. This is a wake-advertisement
limitation, not a different AirDrop wire protocol.
