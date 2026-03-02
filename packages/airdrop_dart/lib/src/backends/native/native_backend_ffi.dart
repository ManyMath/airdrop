import 'dart:ffi';
import 'dart:io';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

import '../../airdrop_backend.dart';
import '../../ble_device.dart';
import '../../exceptions.dart';

AirdropBackend? createNativeBackend() => FfiBackend();

// --- C ABI signatures, mirroring native/airdrop_cli/src/lib.rs -----------

typedef _ScannerNewNative = Pointer<Void> Function();
typedef _ScannerFreeNative = Void Function(Pointer<Void>);
typedef _ScannerFree = void Function(Pointer<Void>);
typedef _StartScanNative = Int32 Function(Pointer<Void>);
typedef _StartScan = int Function(Pointer<Void>);
typedef _StopScanNative = Int32 Function(Pointer<Void>);
typedef _StopScan = int Function(Pointer<Void>);
typedef _IsScanningNative = Int32 Function(Pointer<Void>);
typedef _IsScanning = int Function(Pointer<Void>);
typedef _GetDevicesNative = AirdropDeviceListFfi Function(Pointer<Void>);
typedef _GetDevices = AirdropDeviceListFfi Function(Pointer<Void>);
typedef _DeviceListFreeNative = Void Function(AirdropDeviceListFfi);
typedef _DeviceListFree = void Function(AirdropDeviceListFfi);
typedef _LastErrorNative = Pointer<Utf8> Function();
typedef _LastError = Pointer<Utf8> Function();

// Mirrors the C struct AirdropDevice.
final class AirdropDeviceFfi extends Struct {
  external Pointer<Utf8> id;
  external Pointer<Utf8> name;
  @Int16()
  external int rssi;
  @Int32()
  external int isAirdrop;
  external Pointer<Uint8> manufacturerData;
  @Uint32()
  external int manufacturerDataLen;
}

// Mirrors the C struct AirdropDeviceList.
final class AirdropDeviceListFfi extends Struct {
  external Pointer<AirdropDeviceFfi> devices;
  @Uint32()
  external int count;
}

class NativeLibrary {
  static String? overridePath;
  static DynamicLibrary? _opened;
  static bool _attempted = false;

  static String get _fileName => switch (Platform.operatingSystem) {
    'windows' => 'airdrop_cli.dll',
    'macos' || 'ios' => 'libairdrop_cli.dylib',
    _ => 'libairdrop_cli.so',
  };

  static DynamicLibrary? open() {
    if (_attempted) return _opened;
    _attempted = true;
    for (final candidate in _candidates()) {
      try {
        _opened = DynamicLibrary.open(candidate);
        return _opened;
      } on Object {
        // Try the next candidate.
      }
    }
    if (Platform.isMacOS || Platform.isIOS) {
      try {
        final p = DynamicLibrary.process();
        p.lookup<NativeFunction<_ScannerNewNative>>('airdrop_scanner_new');
        _opened = p;
      } on Object {
        // Fall through.
      }
    }
    return _opened;
  }

  static Iterable<String> _candidates() sync* {
    if (overridePath != null) yield overridePath!;
    final fromEnv = Platform.environment['AIRDROP_CLI_LIB'];
    if (fromEnv != null && fromEnv.isNotEmpty) yield fromEnv;
    yield _fileName;
    if (Platform.isMacOS || Platform.isIOS) {
      yield 'airdrop_flutter.framework/airdrop_flutter';
    }
    var dir = Directory.current.absolute;
    for (var i = 0; i < 6; i++) {
      for (final profile in ['release', 'debug']) {
        yield '${dir.path}/native/airdrop_cli/target/$profile/$_fileName';
      }
      final parent = dir.parent;
      if (parent.path == dir.path) break;
      dir = parent;
    }
  }
}

class _Bindings {
  _Bindings(DynamicLibrary lib)
    : scannerNew = lib.lookupFunction<_ScannerNewNative, _ScannerNewNative>(
        'airdrop_scanner_new',
      ),
      scannerFree = lib.lookupFunction<_ScannerFreeNative, _ScannerFree>(
        'airdrop_scanner_free',
      ),
      startScan = lib.lookupFunction<_StartScanNative, _StartScan>(
        'airdrop_start_scan',
      ),
      stopScan = lib.lookupFunction<_StopScanNative, _StopScan>(
        'airdrop_stop_scan',
      ),
      isScanning = lib.lookupFunction<_IsScanningNative, _IsScanning>(
        'airdrop_is_scanning',
      ),
      getDevices = lib.lookupFunction<_GetDevicesNative, _GetDevices>(
        'airdrop_get_devices',
      ),
      deviceListFree =
          lib.lookupFunction<_DeviceListFreeNative, _DeviceListFree>(
            'airdrop_device_list_free',
          ),
      lastError = lib.lookupFunction<_LastErrorNative, _LastError>(
        'airdrop_last_error',
      );

  final Pointer<Void> Function() scannerNew;
  final _ScannerFree scannerFree;
  final _StartScan startScan;
  final _StopScan stopScan;
  final _IsScanning isScanning;
  final _GetDevices getDevices;
  final _DeviceListFree deviceListFree;
  final _LastError lastError;
}

class FfiBackend extends AirdropBackend {
  _Bindings? _bindings;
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
    final lib = NativeLibrary.open();
    if (lib == null) return _available = false;
    try {
      _bindings = _Bindings(lib);
      _available = true;
    } on Object {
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
    _scanner = _bindings!.scannerNew();
    if (_scanner == nullptr) {
      throw ScanException('airdrop_scanner_new failed: ${_lastError()}');
    }
  }

  String _lastError() {
    final ptr = _bindings!.lastError();
    return ptr == nullptr ? 'unknown error' : ptr.toDartString();
  }

  @override
  Future<void> startScan() async {
    if (_scanner == nullptr) await initialize();
    final result = _bindings!.startScan(_scanner);
    if (result != 0) {
      throw ScanException('start scan failed: ${_lastError()}');
    }
  }

  @override
  Future<void> stopScan() async {
    if (_scanner != nullptr) {
      _bindings!.stopScan(_scanner);
    }
  }

  @override
  bool get isScanning {
    if (_scanner == nullptr) return false;
    return _bindings!.isScanning(_scanner) == 1;
  }

  @override
  Future<List<BleDevice>> getDevices() async {
    if (_scanner == nullptr) return [];
    final list = _bindings!.getDevices(_scanner);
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
      _bindings!.deviceListFree(list);
    }
  }

  @override
  Future<void> dispose() async {
    if (_scanner != nullptr) {
      _bindings!.scannerFree(_scanner);
      _scanner = nullptr;
    }
  }
}
