/// Cross-platform BLE scanning, Apple Continuity parsing, and AirDrop transfer
/// for Dart and Flutter (rebased onto MIT `owly-airdrop` + `btleplug`).
///
/// `airdrop` is pure Dart with no Flutter dependency, so it works in CLI tools
/// as well as Flutter apps. Native BLE scanning and `owly-airdrop` mDNS/TLS/HTTP
/// transfers are reached over FFI via Dart build hooks.
library;

export 'src/airdrop.dart';
export 'src/airdrop_backend.dart';
export 'src/backends/silent_backend.dart';
export 'src/backends/web/web_ble_backend.dart';
export 'src/ble_device.dart';
export 'src/capabilities.dart';
export 'src/continuity.dart';
export 'src/exceptions.dart';
export 'src/transfer.dart';
