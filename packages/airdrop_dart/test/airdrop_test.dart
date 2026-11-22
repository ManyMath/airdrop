@TestOn('vm')
library;

import 'dart:async';
import 'dart:typed_data';

import 'package:airdrop_dart/airdrop_dart.dart';
import 'package:test/test.dart';

class _FakeBackend extends AirdropBackend {
  _FakeBackend(this.name, {this.initializeGate, this.throwOnDispose = false});

  @override
  final String name;
  final Completer<void>? initializeGate;
  final bool throwOnDispose;
  bool scanning = false;
  bool disposed = false;

  @override
  bool get isAvailable => true;

  @override
  int get priority => 1000;

  @override
  bool get isScanning => scanning;

  @override
  Future<void> initialize() async => initializeGate?.future;

  @override
  Future<void> startScan() async => scanning = true;

  @override
  Future<void> stopScan() async => scanning = false;

  @override
  Future<List<BleDevice>> getDevices() async => [];

  @override
  Future<void> dispose() async {
    disposed = true;
    scanning = false;
    if (throwOnDispose) throw StateError('dispose failed for $name');
  }
}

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

  test('backend switching is rejected while a scan is active', () async {
    final first = _FakeBackend('first');
    final second = _FakeBackend('second');
    Airdrop.registerBackend(first, makeActive: true);

    await Airdrop.startScan();
    expect(
      () => Airdrop.registerBackend(second, makeActive: true),
      throwsStateError,
    );
    expect(() => Airdrop.useBackend('silent'), throwsStateError);

    await Airdrop.stopScan();
    expect(first.scanning, isFalse);
  });

  test('reset waits for an in-flight start and disposes it', () async {
    final gate = Completer<void>();
    final backend = _FakeBackend('gated', initializeGate: gate);
    Airdrop.registerBackend(backend, makeActive: true);

    final start = Airdrop.startScan();
    final reset = Airdrop.reset();
    gate.complete();
    await start;
    await reset;

    expect(backend.disposed, isTrue);
    expect(backend.scanning, isFalse);
  });

  test('reset disposes every backend even when one fails', () async {
    final failing = _FakeBackend('failing', throwOnDispose: true);
    final healthy = _FakeBackend('healthy');
    Airdrop.registerBackend(failing, makeActive: true);
    await Airdrop.startScan();
    await Airdrop.stopScan();
    Airdrop.registerBackend(healthy, makeActive: true);
    await Airdrop.startScan();
    await Airdrop.stopScan();

    await expectLater(Airdrop.reset(), throwsStateError);
    expect(failing.disposed, isTrue);
    expect(healthy.disposed, isTrue);
  });
}
