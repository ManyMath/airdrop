import 'dart:async';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'package:web/web.dart' as web;

import '../../airdrop_backend.dart';
import '../../ble_device.dart';
import '../../continuity.dart';
import '../../exceptions.dart';

const int _maxCachedDevices = 1024;

@JS('navigator.bluetooth')
external _Bluetooth? get _navigatorBluetooth;

extension type _Bluetooth._(JSObject _) implements JSObject {
  external JSPromise<JSBoolean> getAvailability();

  external JSPromise<_BluetoothLEScan> requestLEScan(
    _BluetoothLEScanOptions options,
  );
}

extension type _BluetoothLEScanFilterInit._(JSObject _) implements JSObject {
  external factory _BluetoothLEScanFilterInit({
    JSArray<_BluetoothManufacturerDataFilterInit>? manufacturerData,
  });
}

extension type _BluetoothManufacturerDataFilterInit._(JSObject _)
    implements JSObject {
  external factory _BluetoothManufacturerDataFilterInit({
    int companyIdentifier,
  });
}

extension type _BluetoothLEScanOptions._(JSObject _) implements JSObject {
  external factory _BluetoothLEScanOptions({
    JSArray<_BluetoothLEScanFilterInit>? filters,
    bool keepRepeatedDevices,
  });
}

extension type _BluetoothLEScan._(JSObject _) implements JSObject {
  external void stop();
}

extension type _BluetoothDevice._(JSObject _) implements JSObject {
  external String get id;
  external String? get name;
}

extension type _BluetoothAdvertisingEvent._(JSObject _) implements JSObject {
  external _BluetoothDevice get device;
  external int? get rssi;
  external _BluetoothManufacturerDataMap get manufacturerData;
}

extension type _BluetoothManufacturerDataMap._(JSObject _)
    implements JSObject {}

extension on _BluetoothManufacturerDataMap {
  _DataView? getByCompanyId(int companyId) {
    final result = (this as JSObject).callMethod('get'.toJS, companyId.toJS);
    if (result == null || result.isUndefinedOrNull) return null;
    return result as _DataView;
  }
}

extension type _DataView._(JSObject _) implements JSObject {
  external int get byteLength;
  external int getUint8(int byteOffset);
}

Uint8List? _extractAppleManufacturerData(_BluetoothAdvertisingEvent event) {
  final dataView = event.manufacturerData.getByCompanyId(appleCompanyId);
  if (dataView == null) return null;

  final length = dataView.byteLength;
  if (length == 0) return null;

  final bytes = Uint8List(length);
  for (var i = 0; i < length; i++) {
    bytes[i] = dataView.getUint8(i);
  }
  return bytes;
}

/// Web Bluetooth [AirdropBackend] using `navigator.bluetooth.requestLEScan()`
/// to passively capture Apple `0x004C` Continuity advertisements in browsers.
///
/// Requires Chrome 79+ on HTTPS / localhost with
/// `chrome://flags/#enable-experimental-web-platform-features` enabled.
class WebBleBackend extends AirdropBackend {
  final Map<String, BleDevice> _devices = {};
  _BluetoothLEScan? _scan;
  StreamSubscription<web.Event>? _eventSub;
  Future<void>? _startFuture;
  bool _scanning = false;
  bool _available = false;
  bool _probed = false;

  @override
  String get name => 'web_ble';

  @override
  bool get isAvailable {
    if (_probed) return _available;
    _probed = true;
    try {
      final bt = _navigatorBluetooth;
      _available = bt != null && (bt as JSObject).has('requestLEScan');
    } catch (_) {
      _available = false;
    }
    return _available;
  }

  @override
  int get priority => 50;

  @override
  Future<void> initialize() async {
    if (!isAvailable) {
      throw const NoBackendAvailableException(
        'Web Bluetooth requestLEScan() is not available. Ensure HTTPS/localhost '
        'with Chrome #enable-experimental-web-platform-features.',
      );
    }
    try {
      final available =
          (await _navigatorBluetooth!.getAvailability().toDart).toDart;
      if (!available) {
        throw const ScanException('Bluetooth adapter is not available.');
      }
    } on ScanException {
      rethrow;
    } catch (_) {
      // getAvailability is optional across user agents.
    }
  }

  @override
  Future<void> startScan() {
    if (_scanning) return Future<void>.value();
    final pending = _startFuture;
    if (pending != null) return pending;
    final started = _startScan();
    _startFuture = started;
    return started.whenComplete(() => _startFuture = null);
  }

  Future<void> _startScan() async {
    _devices.clear();

    final bt = _navigatorBluetooth;
    if (bt == null || !(bt as JSObject).has('requestLEScan')) {
      throw const ScanException(
        'navigator.bluetooth.requestLEScan() is unavailable.',
      );
    }

    try {
      _scan = await bt
          .requestLEScan(
            _BluetoothLEScanOptions(
              filters: [
                _BluetoothLEScanFilterInit(
                  manufacturerData: [
                    _BluetoothManufacturerDataFilterInit(
                      companyIdentifier: appleCompanyId,
                    ),
                  ].toJS,
                ),
              ].toJS,
              keepRepeatedDevices: true,
            ),
          )
          .toDart;

      _eventSub = _addEventListener(
        bt as JSObject,
        'advertisementreceived',
      ).listen(_onAdvertisement);
      _scanning = true;
    } catch (e) {
      await _eventSub?.cancel();
      _eventSub = null;
      try {
        _scan?.stop();
      } catch (_) {
        // Preserve the startup error below.
      }
      _scan = null;
      _scanning = false;
      throw ScanException('Web Bluetooth requestLEScan failed: $e');
    }
  }

  void _onAdvertisement(web.Event rawEvent) {
    final event = rawEvent as _BluetoothAdvertisingEvent;
    final device = event.device;
    final appleData = _extractAppleManufacturerData(event);
    final isAirdrop =
        appleData != null &&
        AirdropPayload.fromManufacturerData(appleData) != null;

    // A nearby transmitter can rotate addresses/identifiers indefinitely.
    // Keep the passive-scan cache bounded just like the native backend.
    if (!_devices.containsKey(device.id) &&
        _devices.length >= _maxCachedDevices) {
      _devices.remove(_devices.keys.first);
    }
    _devices[device.id] = BleDevice(
      id: device.id,
      name: device.name,
      rssi: event.rssi ?? 0,
      isAirdrop: isAirdrop,
      manufacturerData: appleData,
    );
  }

  @override
  Future<void> stopScan() async {
    _scanning = false;
    await _eventSub?.cancel();
    _eventSub = null;
    _scan?.stop();
    _scan = null;
  }

  @override
  bool get isScanning => _scanning;

  @override
  Future<List<BleDevice>> getDevices() async => _devices.values.toList();

  @override
  Future<void> dispose() async {
    await stopScan();
    _devices.clear();
  }
}

Stream<web.Event> _addEventListener(JSObject target, String type) {
  late final JSFunction listener;
  final controller = StreamController<web.Event>.broadcast(
    sync: true,
    onCancel: () {
      target.callMethod('removeEventListener'.toJS, type.toJS, listener);
    },
  );
  listener = ((web.Event e) {
    controller.add(e);
  }).toJS;
  target.callMethod('addEventListener'.toJS, type.toJS, listener);
  return controller.stream;
}
