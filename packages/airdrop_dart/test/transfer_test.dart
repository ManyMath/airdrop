@TestOn('vm')
library;

import 'dart:io';
import 'dart:typed_data';

import 'package:airdrop_dart/airdrop_dart.dart';
import 'package:test/test.dart';

void main() {
  test(
    'AirdropTransfer exposes owly-airdrop support and matches pure-Dart v3 advert builder',
    () {
      expect(AirdropTransfer.isSupported, isTrue);

      final tag = Uint8List.fromList([0xde, 0xad, 0xbe]);
      final hashes = [
        Uint8List.fromList([0x11, 0x22]),
        Uint8List.fromList([0x33, 0x44]),
      ];

      final ffiBytes = AirdropTransfer.buildBleAdvertV3(
        tag: tag,
        hashes: hashes,
      );
      final dartBytes = encodeBleAdvertV3(tag: tag, hashes: hashes);
      expect(ffiBytes, orderedEquals(dartBytes));

      final parsed = AirdropPayload.fromManufacturerData(ffiBytes);
      expect(parsed, isNotNull);
      expect(parsed!.version, 3);
      expect(parsed.tagHex, 'deadbe');
      expect(parsed.appleIdHashHex, '1122');
      expect(parsed.phoneHashHex, '3344');
      expect(parsed.emailHashHex, '0000');
      expect(parsed.email2HashHex, '0000');
    },
  );

  test(
    'interfaceScopeId and interfaceLinkLocalIpv6 handle missing interface',
    () {
      expect(AirdropTransfer.interfaceScopeId('no-such-iface-999'), 0);
      expect(
        AirdropTransfer.interfaceLinkLocalIpv6('no-such-iface-999'),
        isNull,
      );
    },
  );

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

  test(
    'interactive ASK-3 accept, decline, URL share, and streaming sendFiles progress',
    () async {
      final recvDir = await Directory.systemTemp.createTemp(
        'airdrop_dart_ask3_recv_',
      );
      final sendDir = await Directory.systemTemp.createTemp(
        'airdrop_dart_ask3_send_',
      );
      final binFile = File('${sendDir.path}/streamed.bin');
      final binBytes = List<int>.filled(32 * 1024, 0x42);
      await binFile.writeAsBytes(binBytes);

      final receiver = await AirdropReceiver.start(
        bindAddress: '::1',
        port: 0,
        computerName: 'InteractiveRx',
        modelName: 'TestUnit',
        saveDir: recvDir.path,
        registerMdns: false,
        autoAccept: false,
      );

      final sub = receiver.eventsStream(
        pollInterval: const Duration(milliseconds: 15),
      );
      final seenRequests = <AirdropReceiveEvent>[];
      final seenUrls = <AirdropReceiveEvent>[];
      var acceptNext = true;

      final listener = sub.listen((ev) {
        if (ev.kind == 'request') {
          seenRequests.add(ev);
          final reqId = ev.id!;
          if (acceptNext) {
            expect(receiver.accept(reqId), isTrue);
          } else {
            expect(receiver.decline(reqId), isTrue);
          }
        } else if (ev.kind == 'urls') {
          seenUrls.add(ev);
        }
      });

      try {
        // 1. Streaming file send + interactive accept
        final task = await AirdropTransfer.startSendFiles(
          address: '::1',
          port: receiver.port,
          senderName: 'StreamSender',
          paths: [binFile.path],
        );
        try {
          final snapshots = await task
              .progressStream(pollInterval: const Duration(milliseconds: 15))
              .toList();
          expect(snapshots, isNotEmpty);
          final last = snapshots.last;
          expect(last.done, isTrue);
          expect(last.result?.status, AirdropSendStatus.delivered);
          expect(
            seenRequests.any(
              (r) => r.files.any((f) => f.name == 'streamed.bin'),
            ),
            isTrue,
          );
          expect(await File('${recvDir.path}/streamed.bin').exists(), isTrue);
        } finally {
          task.dispose();
        }

        // 2. Interactive decline
        acceptNext = false;
        final declineTask = await AirdropTransfer.startSendFiles(
          address: '::1',
          port: receiver.port,
          senderName: 'DeclinedSender',
          paths: [binFile.path],
        );
        try {
          final declinedResult = await declineTask.result;
          expect(declinedResult.status, AirdropSendStatus.declined);
        } finally {
          declineTask.dispose();
        }

        // 3. URL share over ASK-4 with interactive accept
        acceptNext = true;
        final urlResult = await AirdropTransfer.sendUrls(
          address: '::1',
          port: receiver.port,
          senderName: 'UrlSender',
          urls: ['https://git.manymath.com/sneurlax/airdrop'],
        );
        expect(urlResult.status, AirdropSendStatus.delivered);
        await Future<void>.delayed(const Duration(milliseconds: 50));
        expect(
          seenUrls.any(
            (e) => e.urls.contains('https://git.manymath.com/sneurlax/airdrop'),
          ),
          isTrue,
        );
      } finally {
        await listener.cancel();
        await receiver.stop();
        await recvDir.delete(recursive: true);
        await sendDir.delete(recursive: true);
      }
    },
  );
}
