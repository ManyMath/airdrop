import 'ble_device.dart';

/// Contract for a BLE scanning backend used by [Airdrop].
abstract class AirdropBackend {
  String get name;
  bool get isAvailable;
  int get priority;

  Future<void> initialize();
  Future<void> startScan();
  Future<void> stopScan();
  bool get isScanning;

  /// Returns a snapshot of BLE devices discovered during the current scan.
  Future<List<BleDevice>> getDevices();
  Future<void> dispose();
}
