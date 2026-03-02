import 'airdrop_backend.dart';
import 'backends/native/native_backend.dart';
import 'backends/silent_backend.dart';
import 'ble_device.dart';
import 'exceptions.dart';

class Airdrop {
  Airdrop._();

  static final List<AirdropBackend> _backends = [];
  static final Set<AirdropBackend> _initialized = Set.identity();
  static AirdropBackend? _active;
  static bool _defaultsRegistered = false;

  static void _ensureDefaults() {
    if (_defaultsRegistered) return;
    _defaultsRegistered = true;
    final native = createNativeBackend();
    if (native != null) registerBackend(native);
    registerBackend(SilentBackend());
  }

  static List<AirdropBackend> get backends {
    _ensureDefaults();
    return List.unmodifiable(_backends);
  }

  static void registerBackend(
    AirdropBackend backend, {
    bool makeActive = false,
  }) {
    _ensureDefaults();
    if (!_backends.contains(backend)) _backends.add(backend);
    if (makeActive) {
      _active = backend;
    } else {
      _active = null;
    }
  }

  static AirdropBackend get backend {
    _ensureDefaults();
    return _active ??= _select();
  }

  static void useBackend(String name) {
    _ensureDefaults();
    final match = _backends.where((b) => b.name == name);
    if (match.isEmpty) {
      throw NoBackendAvailableException(
        'No backend named "$name" is registered.',
      );
    }
    _active = match.first;
  }

  static AirdropBackend _select() {
    final available =
        _backends.where((b) => b.isAvailable).toList()
          ..sort((a, b) => b.priority.compareTo(a.priority));
    if (available.isEmpty) throw const NoBackendAvailableException();
    return available.first;
  }

  static Future<void> startScan() async {
    final b = backend;
    if (!_initialized.contains(b)) {
      await b.initialize();
      _initialized.add(b);
    }
    await b.startScan();
  }

  static Future<void> stopScan() async {
    final b = backend;
    if (_initialized.contains(b)) {
      await b.stopScan();
    }
  }

  static bool get isScanning => backend.isScanning;

  static Future<List<BleDevice>> getDevices() async {
    final b = backend;
    if (!_initialized.contains(b)) return [];
    return b.getDevices();
  }

  static Future<void> reset() async {
    for (final b in _initialized) {
      await b.dispose();
    }
    _initialized.clear();
    _backends.clear();
    _active = null;
    _defaultsRegistered = false;
  }
}
