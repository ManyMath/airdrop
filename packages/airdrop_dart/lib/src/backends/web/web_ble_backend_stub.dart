import '../../airdrop_backend.dart';
import '../../ble_device.dart';

/// VM stub for [WebBleBackend]; on browsers with `dart:js_interop` this resolves
/// to the Web Bluetooth implementation using `navigator.bluetooth.requestLEScan()`.
class WebBleBackend extends AirdropBackend {
  @override
  String get name => 'web_ble';

  @override
  bool get isAvailable => false;

  @override
  int get priority => 50;

  @override
  bool get isScanning => false;

  @override
  Future<void> initialize() async {
    throw UnsupportedError('WebBleBackend is only supported on the web.');
  }

  @override
  Future<void> startScan() async {
    throw UnsupportedError('WebBleBackend is only supported on the web.');
  }

  @override
  Future<void> stopScan() async {}

  @override
  Future<List<BleDevice>> getDevices() async => const [];

  @override
  Future<void> dispose() async {}
}
