import 'dart:typed_data';

import 'package:airdrop_dart/airdrop_dart.dart';
import 'package:test/test.dart';

void main() {
  tearDown(() async {
    await Airdrop.reset();
  });

  test('silent backend is always available', () {
    final silent = SilentBackend();
    expect(silent.isAvailable, isTrue);
    expect(silent.name, 'silent');
    expect(silent.priority, -1000);
  });

  test('silent backend scan lifecycle', () async {
    final silent = SilentBackend();
    await silent.initialize();
    expect(silent.isScanning, isFalse);
    await silent.startScan();
    expect(silent.isScanning, isTrue);
    final devices = await silent.getDevices();
    expect(devices, isEmpty);
    await silent.stopScan();
    expect(silent.isScanning, isFalse);
  });

  test('BleDevice toString', () {
    final device = BleDevice(
      id: 'abc-123',
      name: 'Test',
      rssi: -42,
      isAirdrop: true,
    );
    expect(device.toString(), contains('abc-123'));
    expect(device.toString(), contains('airdrop: true'));
  });

  test('BleDevice default manufacturerData is empty', () {
    final device = BleDevice(id: 'x');
    expect(device.manufacturerData, isA<Uint8List>());
    expect(device.manufacturerData.length, 0);
  });

  test('Airdrop falls back to silent backend when no FFI', () {
    expect(Airdrop.backend.name, anyOf('ffi', 'silent'));
    expect(Airdrop.backend.isAvailable, isTrue);
  });

  test('WebBleBackend stub reports unavailable on VM', () {
    final webBle = WebBleBackend();
    expect(webBle.name, 'web_ble');
    expect(webBle.priority, 50);
    expect(webBle.isAvailable, isFalse);
    expect(webBle.isScanning, isFalse);
  });
}
