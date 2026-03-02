import '../airdrop_backend.dart';
import '../ble_device.dart';

class SilentBackend extends AirdropBackend {
  bool _scanning = false;

  @override
  String get name => 'silent';

  @override
  bool get isAvailable => true;

  @override
  int get priority => -1000;

  @override
  Future<void> initialize() async {}

  @override
  Future<void> startScan() async {
    _scanning = true;
  }

  @override
  Future<void> stopScan() async {
    _scanning = false;
  }

  @override
  bool get isScanning => _scanning;

  @override
  Future<List<BleDevice>> getDevices() async => [];

  @override
  Future<void> dispose() async {
    _scanning = false;
  }
}
