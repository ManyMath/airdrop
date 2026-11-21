@TestOn('vm')
library;

import 'dart:io';
import 'dart:typed_data';

import 'package:airdrop_dart/airdrop_dart.dart';
import 'package:test/test.dart';

void main() {
  test(
    'AirdropTransfer exposes owly-airdrop support and v3 BLE advert builder',
    () {
      expect(AirdropTransfer.isSupported, isTrue);

      final advert = AirdropTransfer.buildBleAdvertV3(
        tag: Uint8List.fromList([0xde, 0xad, 0xbe]),
        hashes: [
          Uint8List.fromList([0x11, 0x22]),
          Uint8List.fromList([0x33, 0x44]),
        ],
      );
      final parsed = AirdropPayload.fromManufacturerData(advert);
      expect(parsed, isNotNull);
      expect(parsed!.version, 3);
      expect(parsed.tagHex, 'deadbe');
      expect(parsed.appleIdHashHex, '1122');
      expect(parsed.phoneHashHex, '3344');
      expect(parsed.emailHashHex, '0000');
      expect(parsed.email2HashHex, '0000');
    },
  );

  test('interfaceScopeId returns 0 for unknown interface', () {
    expect(AirdropTransfer.interfaceScopeId('no-such-iface-999'), 0);
  });

  test('full loopback Discover -> Ask -> Upload via owly-airdrop FFI', () async {
    final recvDir = await Directory.systemTemp.createTemp('airdrop_dart_recv_');
    final sendDir = await Directory.systemTemp.createTemp('airdrop_dart_send_');
    final sampleFile = File('${sendDir.path}/sample.txt');
    const contents = 'Hello from airdrop_dart over owly-airdrop!';
    await sampleFile.writeAsString(contents);

    final receiver = await AirdropReceiver.start(
      bindAddress: '::1',
      port: 0,
      computerName: 'DartLoopback',
      modelName: 'DartHost',
      saveDir: recvDir.path,
      registerMdns: false,
    );
    try {
      expect(receiver.port, greaterThan(0));

      final info = await AirdropTransfer.discoverPeer(
        address: '::1',
        port: receiver.port,
      );
      expect(info.found, isTrue);
      expect(info.computerName, 'DartLoopback');
      expect(info.modelName, 'DartHost');

      final res = await AirdropTransfer.sendFiles(
        address: '::1',
        port: receiver.port,
        senderName: 'DartSender',
        paths: [sampleFile.path],
      );
      expect(res.status, AirdropSendStatus.delivered);

      final events = receiver.pollEvents();
      expect(
        events.any(
          (e) =>
              e.kind == 'received' &&
              e.paths.any((p) => p.endsWith('sample.txt')),
        ),
        isTrue,
        reason:
            'expected received event, got: ${events.map((e) => e.kind).toList()}',
      );
      final landed = File('${recvDir.path}/sample.txt');
      expect(await landed.exists(), isTrue);
      expect(await landed.readAsString(), contents);
    } finally {
      await receiver.stop();
      await recvDir.delete(recursive: true);
      await sendDir.delete(recursive: true);
    }
  });
}
