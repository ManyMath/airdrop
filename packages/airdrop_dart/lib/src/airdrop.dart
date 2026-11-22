import 'dart:async';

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
  static AirdropBackend? _scanBackend;
  static bool _defaultsRegistered = false;
  static Future<void> _lifecycleTail = Future<void>.value();
  static int _pendingLifecycleOperations = 0;

  static Future<T> _runLifecycle<T>(Future<T> Function() operation) {
    final result = Completer<T>();
    _pendingLifecycleOperations++;
    _lifecycleTail = _lifecycleTail.then((_) async {
      try {
        result.complete(await operation());
      } catch (error, stackTrace) {
        result.completeError(error, stackTrace);
      } finally {
        _pendingLifecycleOperations--;
      }
    });
    return result.future;
  }

  static void _requireIdleLifecycle(String operation) {
    if (_pendingLifecycleOperations != 0) {
      throw StateError(
        'Cannot $operation while an Airdrop lifecycle operation is pending.',
      );
    }
    if (_scanBackend != null) {
      throw StateError('Cannot $operation while a BLE scan is active.');
    }
  }

  static void _ensureDefaults() {
    if (_defaultsRegistered) return;
    _defaultsRegistered = true;
    final native = createNativeBackend();
    if (native != null) _backends.add(native);
    _backends.add(SilentBackend());
  }

  static List<AirdropBackend> get backends {
    _ensureDefaults();
    return List.unmodifiable(_backends);
  }

  static void registerBackend(
    AirdropBackend backend, {
    bool makeActive = false,
  }) {
    _requireIdleLifecycle('register a backend');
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
    _requireIdleLifecycle('switch backends');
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
    final available = _backends.where((b) => b.isAvailable).toList()
      ..sort((a, b) => b.priority.compareTo(a.priority));
    if (available.isEmpty) throw const NoBackendAvailableException();
    return available.first;
  }

  static Future<void> startScan() => _runLifecycle(() async {
    final b = backend;
    if (!_initialized.contains(b)) {
      await b.initialize();
      _initialized.add(b);
    }
    await b.startScan();
    _scanBackend = b;
  });

  static Future<void> stopScan() => _runLifecycle(() async {
    final b = _scanBackend ?? backend;
    if (_initialized.contains(b)) {
      await b.stopScan();
    }
    if (identical(_scanBackend, b)) _scanBackend = null;
  });

  static bool get isScanning => (_scanBackend ?? backend).isScanning;

  static Future<List<BleDevice>> getDevices() async {
    final b = _scanBackend ?? backend;
    if (!_initialized.contains(b)) return [];
    return b.getDevices();
  }

  static Future<void> reset() => _runLifecycle(() async {
    Object? firstError;
    StackTrace? firstStackTrace;
    final initialized = _initialized.toList(growable: false);
    try {
      for (final b in initialized) {
        try {
          await b.dispose();
        } catch (error, stackTrace) {
          firstError ??= error;
          firstStackTrace ??= stackTrace;
        }
      }
    } finally {
      _initialized.clear();
      _backends.clear();
      _active = null;
      _scanBackend = null;
      _defaultsRegistered = false;
    }
    if (firstError != null) {
      Error.throwWithStackTrace(firstError, firstStackTrace!);
    }
  });
}
