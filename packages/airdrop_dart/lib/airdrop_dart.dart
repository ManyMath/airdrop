/// Cross-platform BLE scanning and AirDrop discovery for Dart and Flutter.
///
/// `airdrop_dart` is pure Dart with no Flutter dependency, so it works in CLI
/// tools as well as Flutter apps. Native BLE scanning is reached over FFI;
/// see [AirdropBackend] for the pluggable backend contract and [Airdrop] for
/// the entry point.
library;

export 'src/airdrop.dart';
export 'src/airdrop_backend.dart';
export 'src/backends/silent_backend.dart';
export 'src/ble_device.dart';
export 'src/continuity.dart';
export 'src/exceptions.dart';
