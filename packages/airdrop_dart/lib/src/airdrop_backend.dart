import 'ble_device.dart';

abstract class AirdropBackend {
  String get name;
  bool get isAvailable;
  int get priority;

  Future<void> initialize();
  Future<void> startScan();
  Future<void> stopScan();
  bool get isScanning;
  Future<List<BleDevice>> getDevices();
  Future<void> dispose();
}
