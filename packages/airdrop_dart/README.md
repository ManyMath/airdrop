# airdrop

BLE scanning, Apple Continuity parsing, BLE wake advertising, Bonjour P2P/AWDL discovery, and AirDrop discovery/transfer for Dart and Flutter. Pure Dart with no Flutter dependency, so it works in CLI tools as well as Flutter apps.

The native side (`native/`, crate `airdrop_cli`) combines [btleplug](https://crates.io/crates/btleplug) (cross-platform BLE scanning), [owly-airdrop](https://crates.io/crates/owly-airdrop) (MIT, `t4t5/owly` — AirDrop TLS/HTTPS `/Discover`, `/Ask`, `/Upload`, DVZip/gzip CPIO extraction, and `_airdrop._tcp` mDNS), Linux BlueZ D-Bus / Windows WinRT / Android framework BLE wake advertising, and macOS `libSystem` Bonjour P2P/AWDL discovery. A Dart build hook compiles and bundles it whenever you run, test, or build, so Flutter apps depend on this package directly without a plugin wrapper.

```dart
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
final recv = await AirdropReceiver.start(
  bindAddress: '::1',
  saveDir: '/tmp/inbox',
  autoAccept: false,
);

await for (final event in recv.eventsStream()) {
  if (event.kind == 'request') recv.accept(event.id!); // after user consent
}
```

`Airdrop.backend` picks the FFI backend when the native library is present and falls back to `SilentBackend` (always available, never finds anything) otherwise.

## What it does today

- **Event-driven BLE discovery (`Airdrop` + `ContinuityMessage` + `BleDevice`):** Uses `btleplug` `central.events()` across BlueZ/D-Bus (Linux), CoreBluetooth (macOS/iOS), WinRT (Windows), and Android's framework `BluetoothLeScanner` via `AirdropAndroidBridge` (with zero extra `droidplug` Maven dependencies, or `btleplug` fallback when configured), decoding Apple Continuity records (`AirDrop` v1/v3 `0x05`, `Nearby Info` `0x10`, `Proximity Pairing` `0x07`, `Nearby Action` `0x0F`, `iBeacon` `0x02`) plus SHA-256 contact hash matching (`computeEmailHash`, `computePhoneHash`, `matchesEmail`, `matchesPhone`).
- **BLE wake advertising (`AirdropTransfer.startBleWakeAdvert`) & Android USB OTG bridge:** Broadcasts Apple `0x004C` AirDrop v3 wake beacons natively on Linux (BlueZ `org.bluez.LEAdvertisingManager1`, connectable peripheral at 100 ms intervals per `BLE-5`), Windows (WinRT `BluetoothLEAdvertisementPublisher`; note WinRT restricts advertisements to non-connectable `ADV_NONCONN_IND`), and Android (`BluetoothLeAdvertiser`, connectable low-latency legacy advertising, via the [host bridge](android/README.md)). On Android, `AirdropAndroidBridge` also exposes `UsbManager` permission and duplicated-fd handoff (`openUsbDeviceFd`/`closeUsbDeviceFd`) for external 5 GHz USB OTG radios (`owly-userspace`), since stock non-Pixel-Aware Android firmware does not expose Apple's AWDL link directly.
- **Rootless Apple (macOS & iOS/iPadOS) P2P/AWDL discovery, registration & transfer (`AirdropTransfer.browseP2p`, `AirdropReceiver.start`):** Binds directly to Darwin `libSystem` (`DNSServiceBrowse`/`Resolve`/`GetAddrInfo`/`Register`) with `kDNSServiceFlagsIncludeP2P | kDNSServiceFlagsIncludeAWDL` and relays `awdl*`/`llw*` sockets with `SO_RECV_ANYIF` (`0x1104`), activating `awdl0` without root privileges or private Apple portal entitlements. Discovery also probes reachable native AWDL peer routes directly on port 8770 when an Apple receiver is present without resolvable AirDrop mDNS, matching current Owly's DISC-5 behavior. Linux browses `awdl0` supplied by Owly.
- **Linux Avahi D-Bus mDNS coexistence:** When `avahi-daemon` is running on Linux, `_airdrop._tcp` registration and browsing automatically use `org.freedesktop.Avahi` over system D-Bus to avoid `:5353` socket contention, falling back to `owly-airdrop` mDNS otherwise.
- **AirDrop HTTPS / mDNS (`AirdropTransfer` + `AirdropReceiver`):** Supports interactive `ASK-3` accept/decline (`autoAccept: false`, `accept(id)`, `decline(id)`, `eventsStream`), URL sharing (`sendUrls`), cancellable streaming progress file sends (`startSendFiles` -> `AirdropSendTask`), `interfaceScopeId` (Unix & Windows), and `interfaceLinkLocalIpv6`.
- **Web (`WebBleBackend`):** On browsers supporting passive `navigator.bluetooth.requestLEScan()` (`chrome://flags/#enable-experimental-web-platform-features`), `Airdrop.backend` selects `WebBleBackend` (`priority: 50`) for Apple `0x004C` Continuity scanning, falling back to `SilentBackend` otherwise. Exposes full pure-Dart Continuity decoding and `buildBleAdvertV3`/`encodeBleAdvertV3`; native `AirdropTransfer` network operations throw `UnsupportedError`. (Note: macOS CoreBluetooth `CBPeripheralManager` strips custom `0x004C` manufacturer data, so native BLE wake advertising is unavailable there.)

### Apple OS interoperability

The transfer implementation uses the `_airdrop._tcp` Bonjour + HTTPS protocol
provided by `owly-airdrop`. When an Apple receiver does not publish resolvable
AirDrop mDNS, direct DISC-5 discovery probes its AWDL route on port 8770 after
the receiver is awake. Unentitled iOS apps do not receive Apple `0x004C`
Continuity payloads, and macOS and iOS `CBPeripheralManager` cannot emit raw
`0x004C` manufacturer advertisements. Waking an idle iOS system receiver
therefore requires Apple's built-in AirDrop browser or BLE wake advertising
from another supported host.

Linux receiver registration uses Owly's repeated AWDL mDNS bursts rather than
ordinary Avahi announcements. A second custom receiver on a Mac's existing
Apple AWDL identity may not appear separately in the iPhone system UI; use a
distinct Owly/AWDL host or the custom receiver for receiver interoperability.

## Requirements

- [rustup](https://rustup.rs), unless a prebuilt library is configured through `hooks.user_defines` or staged under `.dart_tool/prebuilt/<os>_<arch>/`. On the first source build the hook installs the toolchain pinned in `native/rust-toolchain.toml` (Rust 1.94.1) and the target for whatever you are building.
- Dart 3.10 or newer. Flutter 3.38 or newer for Flutter apps.
- Linux: `libdbus-1-dev` (or `dbus-devel` on Fedora) when building from source, plus `avahi-daemon` (optional) and BlueZ for BLE.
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
