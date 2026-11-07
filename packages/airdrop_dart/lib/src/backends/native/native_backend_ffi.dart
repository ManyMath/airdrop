import 'dart:ffi';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

import '../../airdrop_backend.dart';
import '../../ble_device.dart';
import '../../exceptions.dart';
import 'airdrop_ffi_bindings.dart';

/// The default native backend on platforms with `dart:ffi`.
AirdropBackend? createNativeBackend() => FfiBackend();

/// Scans for BLE advertisements by calling the native `airdrop_cli` library
/// over FFI. The library is a code asset the build hook bundles; no path or
/// environment variable is involved in finding it.
class FfiBackend extends AirdropBackend {
  Pointer<Void> _scanner = nullptr;
  bool _available = false;
  bool _probed = false;

  @override
  String get name => 'ffi';

  @override
  int get priority => 100;

  @override
  bool get isAvailable {
    if (_probed) return _available;
    _probed = true;
    // Resolving one symbol proves the asset is present without calling into
    // it; resolution throws when the asset is missing, which is the "not
    // available" answer and lets Airdrop fall back to the silent backend.
    try {
      Native.addressOf<NativeFunction<Pointer<Utf8> Function()>>(
        airdropLastError,
      );
      _available = true;
    } on ArgumentError {
      _available = false;
    }
    return _available;
  }

  @override
  Future<void> initialize() async {
    if (!isAvailable) {
      throw const NoBackendAvailableException(
        'The airdrop_cli library could not be loaded.',
      );
    }
    if (_scanner != nullptr) return;
    _scanner = airdropScannerNew();
    if (_scanner == nullptr) {
      throw ScanException('airdrop_scanner_new failed: ${_lastError()}');
    }
  }

  String _lastError() {
    final ptr = airdropLastError();
    return ptr == nullptr ? 'unknown error' : ptr.toDartString();
  }

  @override
  Future<void> startScan() async {
    if (_scanner == nullptr) await initialize();
    final result = airdropStartScan(_scanner);
    if (result != 0) {
      throw ScanException('start scan failed: ${_lastError()}');
    }
  }

  @override
  Future<void> stopScan() async {
    if (_scanner != nullptr) {
      airdropStopScan(_scanner);
    }
  }

  @override
  bool get isScanning {
    if (_scanner == nullptr) return false;
    return airdropIsScanning(_scanner) == 1;
  }

  @override
  Future<List<BleDevice>> getDevices() async {
    if (_scanner == nullptr) return [];
    final list = airdropGetDevices(_scanner);
    if (list.count == 0 || list.devices == nullptr) return [];
    try {
      final devices = <BleDevice>[];
      for (var i = 0; i < list.count; i++) {
        final d = list.devices[i];
        final id = d.id == nullptr ? '' : d.id.toDartString();
        final deviceName = d.name == nullptr ? null : d.name.toDartString();
        Uint8List? mfrData;
        if (d.manufacturerData != nullptr && d.manufacturerDataLen > 0) {
          mfrData = Uint8List.fromList(
            d.manufacturerData.asTypedList(d.manufacturerDataLen),
          );
        }
        devices.add(
          BleDevice(
            id: id,
            name: deviceName,
            rssi: d.rssi,
            isAirdrop: d.isAirdrop != 0,
            manufacturerData: mfrData,
          ),
        );
      }
      return devices;
    } finally {
      airdropDeviceListFree(list);
    }
  }

  @override
  Future<void> dispose() async {
    if (_scanner != nullptr) {
      airdropScannerFree(_scanner);
      _scanner = nullptr;
    }
  }
}
