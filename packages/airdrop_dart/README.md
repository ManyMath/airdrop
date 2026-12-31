# airdrop

BLE scanning, Apple Continuity parsing, BLE wake advertising, Bonjour P2P/AWDL discovery, and AirDrop discovery/transfer for Dart and Flutter. Pure Dart with no Flutter dependency, so it works in CLI tools as well as Flutter apps.

The native side (`native/`, crate `airdrop_cli`) combines [btleplug](https://crates.io/crates/btleplug) (cross-platform BLE scanning), [owly-airdrop](https://crates.io/crates/owly-airdrop) (MIT, `t4t5/owly` — AirDrop TLS/HTTPS `/Discover`, `/Ask`, `/Upload`, DVZip/gzip CPIO extraction, and `_airdrop._tcp` mDNS), Linux BlueZ D-Bus / Windows WinRT / Android framework BLE wake advertising, and Apple `libSystem` Bonjour P2P/AWDL discovery. A Dart build hook compiles and bundles it whenever you run, test, or build, so Flutter apps depend on this package directly without a plugin wrapper.

```dart
import 'dart:io';
import 'dart:typed_data';

import 'package:airdrop/airdrop.dart';

// 1. BLE Continuity discovery (Apple TLV 0x02, 0x05, 0x07, 0x0F, 0x10)
await Airdrop.startScan();
await Future<void>.delayed(const Duration(seconds: 5));
for (final device in await Airdrop.getDevices()) {
  print('${device.name} ${device.rssi} dBm airdrop=${device.airdropPayload}');
}
await Airdrop.stopScan();

// 2. Wake nearby Apple devices (Linux / Windows / configured Android host)
//    and browse P2P/AWDL where the host has that network transport.
final adv = await AirdropTransfer.startBleWakeAdvert(tag: Uint8List.fromList([0x4d, 0x4d, 0x01]));
final peers = await AirdropTransfer.browseP2p();
await adv.stop();

// 3. Interactive ASK-3 receiver & streaming progress file transfer
final privateInbox = await Directory.systemTemp.createTemp('airdrop-inbox-');
final recv = await AirdropReceiver.start(
  bindAddress: '::1',
  saveDir: privateInbox.path,
  autoAccept: false,
);

await for (final event in recv.eventsStream()) {
  if (event.kind == 'request') recv.accept(event.id!); // after user consent
}
```

`Airdrop.backend` picks the FFI backend when the native library is present and falls back to `SilentBackend` (always available, never finds anything) otherwise.

## Security and privacy

- Keep `autoAccept: false` on reachable interfaces and require explicit user consent. The package bounds connections, uploads, extracted bytes/entries, event queues, peer caches, and URL offers; oversized offers are declined and reported as `requestRejected` events.
- Nearby names, models, file metadata, and URLs are attacker-controlled. Peer display labels are stripped of control/bidirectional-formatting characters and length-bounded, but applications must still use normal UI escaping. Never open a received URL without a separate user action and an allow-list for acceptable schemes.
- AirDrop's TLS protects traffic from passive observation but its self-signed peer certificates do not establish a trusted real-world identity. Device names and 2-byte BLE contact-hash matches are discovery hints, not authentication.
- Contact hashes can be brute-forced to recover likely phone numbers or email addresses. Prefer anonymous BLE advertisements, and never log or retain hashes alongside stable device identifiers, accounts, or location context.
- Use a receiver `saveDir` protected by user-only directory permissions/ACLs. Files inherit the destination's access boundary; the package does not weaken or globally rewrite caller-managed directory permissions.
- File send paths are treated as capabilities. The native boundary rejects a selected path that is itself a symlink, but callers should still choose files from trusted, non-attacker-writable directories and prevent parent-path or file replacement while a transfer is being prepared.
- Prebuilt native libraries configured through `hooks.user_defines` or `.dart_tool/prebuilt` execute with the host application's privileges. Only use artifacts from a trusted, integrity-verified source.

## What it does today

- **Event-driven BLE discovery (`Airdrop` + `ContinuityMessage` + `BleDevice`):** Uses `btleplug` `central.events()` across BlueZ/D-Bus (Linux), CoreBluetooth (macOS/iOS), WinRT (Windows), and Android's framework `BluetoothLeScanner` via `AirdropAndroidBridge` (with zero extra `droidplug` Maven dependencies, or `btleplug` fallback when configured), decoding Apple Continuity records (`AirDrop` v1/v3 `0x05`, `Nearby Info` `0x10`, `Proximity Pairing` `0x07`, `Nearby Action` `0x0F`, `iBeacon` `0x02`) plus SHA-256 contact hash matching (`computeEmailHash`, `computePhoneHash`, `matchesEmail`, `matchesPhone`).
- **BLE wake advertising (`AirdropTransfer.startBleWakeAdvert`) & Android USB OTG bridge:** Broadcasts Apple `0x004C` AirDrop v3 wake beacons via the shared `bluetooth_core::advertise` crate on Linux (BlueZ `org.bluez.LEAdvertisingManager1`, connectable peripheral at 100 ms intervals per `BLE-5`), Windows (WinRT `BluetoothLEAdvertisementPublisher`; note WinRT restricts advertisements to non-connectable `ADV_NONCONN_IND`), and Android (`com.manymath.bluetooth_flutter.BleAdvertiser`, connectable low-latency legacy advertising, via the [host bridge](android/README.md)). On Android, `AirdropAndroidBridge` also exposes `UsbManager` permission and duplicated-fd handoff (`openUsbDeviceFd`/`closeUsbDeviceFd`) for an external MT7612U over USB OTG (`owly-userspace`), since stock non-Pixel-Aware Android firmware does not expose Apple's AWDL link directly.
- **Rootless Apple (macOS & iOS/iPadOS) P2P/AWDL discovery, registration & transfer (`AirdropTransfer.browseP2p`, `AirdropReceiver.start`):** Binds directly to Darwin `libSystem` (`DNSServiceBrowse`/`Resolve`/`GetAddrInfo`/`Register`) with `kDNSServiceFlagsIncludeP2P | kDNSServiceFlagsIncludeAWDL` and relays `awdl*`/`llw*` sockets with `SO_RECV_ANYIF` (`0x1104`), activating `awdl0` without root privileges or private Apple portal entitlements. Discovery also probes reachable native AWDL peer routes directly on port 8770 when an Apple receiver is present without resolvable AirDrop mDNS, matching current Owly's DISC-5 behavior. Linux browses `awdl0` supplied by Owly, and Windows browses and announces over the userspace `awdl0` virtual interface exposed by `owly-userspace`'s Wintun + `WinUSB` bridge (`wintun_awdl`).
- **Linux Avahi D-Bus mDNS coexistence:** When `avahi-daemon` is running on Linux, `_airdrop._tcp` registration and browsing automatically use `org.freedesktop.Avahi` over system D-Bus to avoid `:5353` socket contention, falling back to `owly-airdrop` mDNS otherwise.
- **AirDrop HTTPS / mDNS (`AirdropTransfer` + `AirdropReceiver`):** Supports interactive `ASK-3` accept/decline (`autoAccept: false`, `accept(id)`, `decline(id)`, `eventsStream`), URL sharing (`sendUrls`), cancellable streaming progress file sends (`startSendFiles` -> `AirdropSendTask`), `owlyStatus` (`owlyd` state and dynamic peer-port metadata), `interfaceScopeId` (Unix & Windows), and `interfaceLinkLocalIpv6`.
- **11-layer capability diagnostics (`AirdropCapabilities.probe`):** Reports independent per-stage availability (`available`, `degraded`, `requiresConfiguration`, `requiresExternalHardware`, `blockedByOsApi`) across BLE discovery, BLE wake, AWDL frame observation, AWDL participation, Bonjour, protocol discovery, send, receive, consent/decline, cancellation, and payload integrity.
- **Web (`WebBleBackend`):** On browsers supporting passive `navigator.bluetooth.requestLEScan()` (`chrome://flags/#enable-experimental-web-platform-features`), `Airdrop.backend` selects `WebBleBackend` (`priority: 50`) for Apple `0x004C` Continuity scanning, falling back to `SilentBackend` otherwise. Exposes full pure-Dart Continuity decoding and `buildBleAdvertV3`/`encodeBleAdvertV3`; native `AirdropTransfer` network operations throw `UnsupportedError`. (Note: macOS CoreBluetooth `CBPeripheralManager` strips custom `0x004C` manufacturer data, so native BLE wake advertising is unavailable there.)

## Platform & Compatibility Matrix

### Host / Target Capability Matrix

| Host / Target | BLE Continuity Scan | BLE v3 Wake TX (`0x004C`) | AWDL / P2P Link | Bonjour `_airdrop._tcp` | `/Discover`, `/Ask`, `/Upload` | Apple Share Sheet UI | Setup / Hardware Notes |
|---|---|---|---|---|---|---|---|
| **macOS** (`arm64` / `x86_64`) | Yes (CoreBluetooth; GUI TCC) | Blocked (`CBPeripheralManager` strips `0x004C`) | Yes (`awdl0` + `SO_RECV_ANYIF`) | Yes (`libSystem` P2P + DISC-5) | Yes (send & receive) | Same-host UI filters custom listener on Mac | Run GUI session (`Terminal.app`) for TCC; root `Info.plist` keys + sandbox entitlements if sandboxed |
| **iOS / iPadOS** (`arm64`) | Scans peripherals (`continuity=0` for unentitled apps; `Scanner` guards missing `Info.plist` key) | Blocked (`CBPeripheralManager` strips `0x004C`) | Yes (`awdl0` + `SO_RECV_ANYIF`, standard signing) | Yes (`libSystem` P2P + DISC-5) | Yes (OTA `awdl0` & loopback) | OS share sheet gated by Apple entitlement | Root `<dict>` `Info.plist` keys required; build `Release` (AOT) for standalone launch |
| **iOS Simulator** | No (`blockedByOsApi`) | Blocked | Inactive (`awdl0Index=0`) | Clean no-op (`0` peers) | Loopback (`::1`) only | No | AOT, `CFBundle` probing, and loopback protocol |
| **Linux** (`x86_64` + Owly `MT7612U` USB) | Yes (BlueZ D-Bus) | Yes (BlueZ connectable peripheral, `100 ms`) | Yes (`owlyd` + `MT7612U` `0e8d:7612` `awdl0`) | Yes (`MDNS-7` bursts + Avahi + TLV-2 port) | Yes (OTA `awdl0` bidirectional) | Appears in iOS/macOS AirDrop sheet | Requires `libdbus-1-dev` at build time and active `owly` radio lease |
| **Linux** (`x86_64` / `aarch64`, no AWDL radio) | Yes (BlueZ D-Bus) | Yes (BlueZ peripheral) | Hardware required | Degraded (Avahi LAN only) | Loopback / socket ready (no `awdl0`) | No without `awdl0` | Use a Wi-Fi card that `owly` supports, built in or USB |
| **Android** (with `AirdropAndroidBridge`) | Yes (framework `BluetoothLeScanner` + BLE 5) | Yes (connectable `BluetoothLeAdvertiser` where supported) | External OTG required (stock HAL / non-Wi-Fi-Aware SoCs) | External OTG required (`NSD`/loopback active) | Randomized & `8770` ports (awaits AWDL PHY) | Quick Share interop requires Wi-Fi Aware hardware | NDK `27+`, runtime BLE permissions, [Android host setup](android/README.md); includes `UsbManager` OTG fd bridge |
| **Windows 10/11** (`x86_64` + `owly-userspace` `MT7612U` `awdl0`) | Yes (WinRT) | Degraded (`ADV_NONCONN_IND` non-connectable) | Yes (`wintun_awdl` + `MT7612U` `0e8d:7612` `WinUSB` `awdl0`) | Yes (`MDNS-7` bursts + `_airdrop._tcp` P2P) | Yes (OTA `awdl0` bidirectional) | No (no Apple share sheet UI) | `WinUSB` (`DeviceIdleEnabled=0`, USB3 LPM off), `wintun.dll`, `mt7662` firmware, EUI-64 `fe80::`, inbound firewall allow on `awdl0` |
| **Windows 10/11** (`x86_64`, no AWDL radio) | Yes (WinRT) | Degraded (`ADV_NONCONN_IND` non-connectable) | Hardware / `WinUSB` required | Loopback / LAN only | Loopback / TLS ready | No | NDIS drivers lack Action Frame TX; WSL2 lacks wireless kernel modules |
| **Web** (Chromium) | Opt-in (`WebBleBackend` experimental `requestLEScan`) | Blocked | Unsupported (`UnsupportedError`) | Unsupported (`UnsupportedError`) | Unsupported (`UnsupportedError`) | No | Pure-Dart Continuity TLV decode & contact hashes only |

### Cross-Platform Transfer Compatibility (Sender → Receiver)

| Sender \ Receiver | Apple Native (`macOS` / `iOS`) | `airdrop` on `macOS` | `airdrop` on `iOS` / `iPadOS` | `airdrop` on `Linux` (`owlyd` `awdl0`) | `airdrop` on `Windows` (`wintun_awdl` `awdl0`) | `airdrop` on `Android` |
|---|---|---|---|---|---|---|
| **Apple Native** (`macOS` / `iOS`) | Apple native `awdl0` | Partial (Direct `awdl0`; Mac system UI filters same-host listener) | Partial (`awdl0` receiver `SO_RECV_ANYIF`; Apple sheet UI gated) | OTA `awdl0` (`MDNS-7` burst discovery & delivery) | Compatible `awdl0` protocol (Apple-to-Windows untested) | BLE wake RX only (awaits OTG AWDL PHY) |
| **`airdrop` on `macOS`** | Finder-assisted `browseP2p` (`8770`) + `/Discover` | Self `awdl0` / loopback (`::1`) | OTA `awdl0` (`SO_RECV_ANYIF` + Bonjour P2P) | OTA `awdl0` (bidirectional) | Compatible `awdl0` protocol (macOS-to-Windows untested) | BLE Continuity RX / TX; awaits OTG AWDL PHY |
| **`airdrop` on `iOS` / `iPadOS`** | System AirDrop UI gated (`awdl0` requires peer endpoint) | OTA `awdl0` (`browseP2p` + `sendFiles`) | Loopback (`::1`) / `awdl0` `SO_RECV_ANYIF` | Compatible `awdl0` protocol (`browseP2p` + `sendFiles`) | Compatible `awdl0` protocol (iOS-to-Windows untested) | Loopback / socket stack compatible; awaits OTG AWDL PHY |
| **`airdrop` on `Linux` (`owlyd` `awdl0`)** | `bleWake` (`0x004C`) + `owlyd` `awdl0` (`macOS` peer) | OTA `awdl0` (bidirectional) | Compatible `awdl0` + `bleWake` path | OTA `awdl0` / loopback | OTA `awdl0` (bidirectional files, URLs, decline, cancel) | Bidirectional BLE v3 RF; awaits OTG AWDL PHY |
| **`airdrop` on `Windows` (`wintun_awdl` `awdl0`)** | BLE v3 wake RX (`0x004C`); wake TX starts on Windows 11, and an iPhone on iOS 27.2.1 turned up as a receiver only while it ran, 38 s or more after its start, so that the wake caused it isn't proven | Compatible `awdl0` protocol (Windows-to-macOS untested) | Compatible `awdl0` protocol (Windows-to-iOS untested) | OTA `awdl0` (bidirectional files, URLs, decline, cancel) | Loopback (`::1`) / compatible `awdl0` | BLE Continuity RX/TX; awaits OTG AWDL PHY |
| **Android Quick Share** (AWDL TLV-2) | Requires Wi-Fi Aware hardware oracle | Dynamic port resolution shared (`owly-airdrop`) | Dynamic port resolution shared (`owly-airdrop`) | `owlyd` TLV-2 port parser + receiver ready (awaits Wi-Fi Aware oracle) | `owly-airdrop` TLV-2 stack compatible (awaits Wi-Fi Aware oracle) | Same-stack / awaits AWDL hardware oracle |
| **`airdrop` on `Android`** | BLE v3 wake TX (`0x004C`, `0x05`) only | Loopback protocol stack; awaits OTG AWDL PHY | Awaits `owly-userspace` OTG AWDL PHY | Bidirectional BLE v3 RF + randomized-port protocol stack; awaits OTG AWDL PHY | BLE Continuity RX/TX; awaits OTG AWDL PHY | Bidirectional BLE v3 RF (`Android ↔ Android`) + loopback; awaits OTG AWDL PHY |

## Requirements

- [rustup](https://rustup.rs), unless a prebuilt library is configured through `hooks.user_defines` or staged under `.dart_tool/prebuilt/<os>_<arch>/`. On the first source build the hook installs the toolchain pinned in `native/rust-toolchain.toml` (Rust 1.94.1) and the target for whatever you are building.
- Dart 3.10 or newer. Flutter 3.38 or newer for Flutter apps.
- Linux: `libdbus-1-dev` (or `dbus-devel` on Fedora) when building from source, plus `avahi-daemon` (optional) and BlueZ for BLE.
- Windows: Userspace AWDL (`awdl0`) requires a MediaTek `MT7612U` (`0e8d:7612`) USB dongle bound to `WinUSB` with `DeviceIdleEnabled=0` (plus USB 3 Link Power Management and selective suspend disabled), `wintun.dll` and `mt7662_rom_patch.bin` / `mt7662.bin` via `owly-userspace` `wintun_awdl`, and an inbound Windows Defender Firewall allow rule scoped to interface `awdl0` and the receiver executable (for example `dartvm.exe`) so non-interactive runs do not create an implicit `Block` rule.
- Android: NDK 27 or newer. FFI + TLS transfer builds natively; BLE scanning
  and wake advertising additionally require the explicit
  [Android host setup](android/README.md), including runtime Bluetooth
  permissions on API 31+.
- Apple: Xcode. Host apps using Bluetooth or AWDL/Bonjour on macOS, iOS, and iPadOS must declare
  `NSBluetoothAlwaysUsageDescription`, `NSLocalNetworkUsageDescription`, and
  `NSBonjourServices` containing `_airdrop._tcp` in the **root `<dict>`** of `Info.plist` (not nested inside
  `UIApplicationSceneManifest`, or iOS TCC blocks Bonjour P2P and CoreBluetooth aborts with `SIGABRT`;
  `Scanner::new()` also rejects missing top-level `NSBluetoothAlwaysUsageDescription` before initializing
  `CBCentralManager`); sandboxed macOS apps also need the
  Bluetooth and outgoing/incoming network entitlements appropriate to their use. Standard automatic
  developer signing plus those root `Info.plist` keys are sufficient for programmatic Bonjour P2P and
  `SO_RECV_ANYIF` transfers on physical iOS/iPadOS; Apple reserves
  `com.apple.developer.networking.awdl`, the native system AirDrop share sheet UI, and raw `0x004C` BLE
  peripheral advertising for Apple-entitled system apps, and sandboxed iOS route sysctl enumeration
  gracefully returns empty.

## Building

- `hook/build.dart` runs under `dart run`, `dart test`, `dart build`, and Flutter builds automatically; you never run Cargo manually.
- To bypass Cargo, put `libairdrop_cli.{so,dylib,dll}` at `.dart_tool/prebuilt/<os>_<arch>/` in the package or workspace root. For a durable project configuration, set `hooks.user_defines.airdrop.prebuilt_lib` in the app's `pubspec.yaml` (the workspace-root pubspec for a Dart pub workspace):

  ```yaml
  hooks:
    user_defines:
      airdrop:
        prebuilt_lib: native/linux-arm64/libairdrop_cli.so
  ```

  Arbitrary environment variables are intentionally stripped from Dart's semi-hermetic hook environment and cannot reliably configure this path.
- Run tests from this package directory (`packages/airdrop_dart`). Invoking `dart test packages/airdrop_dart/test` from the workspace root does not activate this package's native-asset hook and therefore cannot exercise FFI tests.
- In a repository checkout, root `tool/test-prebuilt-no-rustup.sh` verifies the complete Linux prebuilt path with sentinel `rustup` and `cargo` executables. It is contributor tooling and is not included in the published package archive.
- `example/host_integration.dart` provides bounded `receive` and `send-file`
  commands for real IPv6 testing between native hosts. Its receiver explicitly
  auto-accepts, so run it only on a controlled test network.
- On Dart 3.13.x a first `dart test` on a fresh clone can occasionally hit a pub shutdown race (`Attempting to send request on closed client`) after the hook completes; rerunning passes.

## License

MIT. See [LICENSE](LICENSE).
