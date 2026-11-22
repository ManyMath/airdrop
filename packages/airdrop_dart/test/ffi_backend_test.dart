@TestOn('vm')
library;

import 'dart:ffi';

import 'package:airdrop_dart/airdrop_dart.dart';
import 'package:airdrop_dart/src/backends/native/airdrop_ffi_bindings.dart';
import 'package:ffi/ffi.dart';
import 'package:test/test.dart';

// These tests reach the library the build hook built. They need no Bluetooth
// adapter: parsing Continuity bytes is pure computation, and creating a
// scanner is allowed to fail with the native error text on hosts without a
// usable BLE stack.
void main() {
  tearDown(() async {
    await Airdrop.reset();
  });

  test('the hook-built library is the active backend', () {
    expect(Airdrop.backend.name, 'ffi');
    expect(Airdrop.backend.isAvailable, isTrue);
  });

  test('airdrop_parse_continuity sees an AirDrop TLV over FFI', () {
    // Nearby Info (0x10, 1 byte) followed by AirDrop (0x05, 18 bytes).
    final payload = List<int>.filled(18, 0)..[8] = 1;
    final bytes = <int>[0x10, 0x01, 0x03, 0x05, 0x12, ...payload];
    final buf = malloc<Uint8>(bytes.length);
    try {
      buf.asTypedList(bytes.length).setAll(0, bytes);
      expect(airdropParseContinuity(buf, bytes.length), 1);
      // Only the Nearby Info record.
      expect(airdropParseContinuity(buf, 3), 0);
    } finally {
      malloc.free(buf);
    }
    expect(airdropParseContinuity(nullptr, 0), -1);
  });

  test('airdrop_last_error is readable before any failure', () {
    final ptr = airdropLastError();
    expect(ptr, isNot(nullptr));
    expect(ptr.toDartString(), isEmpty);
  });

  test('initialize creates a scanner or reports why it cannot', () async {
    final backend = Airdrop.backend;
    try {
      await backend.initialize();
      expect(backend.isScanning, isFalse);
    } on ScanException catch (e) {
      // No adapter, no D-Bus or no BlueZ on this host: the native error path
      // must still produce text through airdrop_last_error.
      expect(e.message, startsWith('airdrop_scanner_new failed: '));
      expect(e.message, isNot(endsWith('unknown error')));
    } finally {
      await backend.dispose();
    }
  });
}
