@TestOn('vm')
library;

import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:airdrop/airdrop.dart';
import 'package:crypto/crypto.dart';
import 'package:test/test.dart';

void main() {
  test('AirdropPeer represents direct AWDL discovery metadata', () {
    const peer = AirdropPeer(
      instance: 'direct-fe801',
      host: 'Joshua’s iPhone',
      address: 'fe80::1',
      scopeId: 16,
      port: 8770,
      flags: 0x08b,
      computerName: 'Joshua’s iPhone',
      modelName: 'iPhone',
      direct: true,
    );
    expect(peer.computerName, 'Joshua’s iPhone');
    expect(peer.modelName, 'iPhone');
    expect(peer.direct, isTrue);
  });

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
    final recvDir = await Directory.systemTemp.createTemp('airdrop_recv_');
    final sendDir = await Directory.systemTemp.createTemp('airdrop_send_');
    final sampleFile = File('${sendDir.path}/sample.txt');
    const contents = 'Hello from airdrop over owly-airdrop!';
    await sampleFile.writeAsString(contents);

    final receiver = await AirdropReceiver.start(
      bindAddress: '::1',
      port: 0,
      computerName: 'DartLoopback',
      modelName: 'DartHost',
      saveDir: recvDir.path,
      registerMdns: false,
      autoAccept: true,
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
        'airdrop_ask3_recv_',
      );
      final sendDir = await Directory.systemTemp.createTemp(
        'airdrop_ask3_send_',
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
      final urlReceived = Completer<void>();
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
          if (!urlReceived.isCompleted) urlReceived.complete();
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
          urls: ['https://github.com/ManyMath/airdrop'],
        );
        expect(urlResult.status, AirdropSendStatus.delivered);
        await urlReceived.future.timeout(const Duration(seconds: 5));
        expect(
          seenUrls.any(
            (e) => e.urls.contains('https://github.com/ManyMath/airdrop'),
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

  test('public FFI inputs reject narrowing and empty payloads', () {
    expect(
      () => AirdropTransfer.discoverPeer(address: '::1', port: 65536),
      throwsRangeError,
    );
    expect(() => AirdropTransfer.browseMdns(scopeId: -1), throwsRangeError);
    expect(
      () => AirdropTransfer.sendFiles(address: '::1', paths: const []),
      throwsArgumentError,
    );
    expect(
      () => AirdropReceiver.start(
        bindAddress: '::1',
        saveDir: Directory.systemTemp.path,
        maxReceiveBytes: 0,
      ),
      throwsRangeError,
    );
    expect(
      () => AirdropReceiver.start(
        bindAddress: '::1',
        saveDir: Directory.systemTemp.path,
        maxConnections: 1025,
      ),
      throwsRangeError,
    );
    expect(
      () => AirdropReceiver.start(
        bindAddress: '::1',
        saveDir: Directory.systemTemp.path,
        maxReceiveEntries: 4097,
      ),
      throwsRangeError,
    );
    expect(
      () => AirdropTransfer.discoverPeer(address: '::1\u0000ignored'),
      throwsArgumentError,
    );
    expect(
      () => AirdropTransfer.sendFiles(
        address: '::1',
        senderName: 'Alice\nAdmin',
        paths: const ['unused'],
      ),
      throwsArgumentError,
    );
    expect(
      () => AirdropTransfer.sendFiles(
        address: '::1',
        senderName: '\u202eAlice',
        paths: const ['unused'],
      ),
      throwsArgumentError,
    );
    expect(
      () => AirdropTransfer.sendUrls(
        address: '::1',
        urls: [List.filled(8193, 'x').join()],
      ),
      throwsRangeError,
    );
    expect(
      () =>
          AirdropTransfer.sendUrls(address: '::1', urls: List.filled(1025, '')),
      throwsRangeError,
    );
    expect(
      () => AirdropTransfer.sendFiles(
        address: '::1',
        paths: List.filled(1025, 'unused'),
      ),
      throwsRangeError,
    );
  });

  test(
    'disposing an active send terminates result and progress polling',
    () async {
      final sendDir = await Directory.systemTemp.createTemp('airdrop_dispose_');
      final sample = File('${sendDir.path}/sample.bin');
      await sample.writeAsBytes(List<int>.filled(1024, 0x5a));
      final task = await AirdropTransfer.startSendFiles(
        address: '::1',
        port: 9,
        paths: [sample.path],
      );
      try {
        final pending = task.result;
        await Future<void>.delayed(Duration.zero);
        task.dispose();
        final result = await pending.timeout(const Duration(seconds: 2));
        expect(
          result.status,
          anyOf(AirdropSendStatus.cancelled, AirdropSendStatus.failed),
        );
        expect(
          () => task.progressStream(pollInterval: Duration.zero),
          throwsArgumentError,
        );
      } finally {
        task.dispose();
        await sendDir.delete(recursive: true);
      }
    },
  );

  test('stopping a receiver releases its bound port', () async {
    final firstDir = await Directory.systemTemp.createTemp('airdrop_stop_1_');
    final secondDir = await Directory.systemTemp.createTemp('airdrop_stop_2_');
    final first = await AirdropReceiver.start(
      bindAddress: '::1',
      port: 0,
      saveDir: firstDir.path,
    );
    final port = first.port;
    await first.stop();

    final second = await AirdropReceiver.start(
      bindAddress: '::1',
      port: port,
      saveDir: secondDir.path,
    );
    try {
      expect(second.port, port);
    } finally {
      await second.stop();
      await firstDir.delete(recursive: true);
      await secondDir.delete(recursive: true);
    }
  });

  test('owlyStatus reports structured daemon and peer metadata', () async {
    final status = await AirdropTransfer.owlyStatus(includeProbe: true);
    expect(status.lease, greaterThanOrEqualTo(0));
    expect(status.peers, isA<List<OwlyPeer>>());
    if (!status.available) {
      expect(status.error, isNotNull);
    }
  });

  test(
    'torture matrix: multi-file, nested dirs, empty file, NFC/NFD/CJK/emoji Unicode, and DVZip streaming SHA-256',
    () async {
      final recvDir = await Directory.systemTemp.createTemp(
        'airdrop_torture_rx_',
      );
      final sendDir = await Directory.systemTemp.createTemp(
        'airdrop_torture_tx_',
      );

      final fileA = File('${sendDir.path}/multi_1.txt')
        ..writeAsStringSync('alpha-content-1');
      final fileB = File('${sendDir.path}/multi_2.txt')
        ..writeAsStringSync('beta-content-2');
      final emptyFile = File('${sendDir.path}/zero.bin')..writeAsBytesSync([]);
      final unicodeNfc = File(
        '${sendDir.path}/caf\u00e9_\u{1f680}_\u65e5\u672c\u8a9e.txt',
      )..writeAsStringSync('nfc-emoji-cjk');
      final unicodeNfd = File('${sendDir.path}/cafe\u0301_nfd.txt')
        ..writeAsStringSync('nfd-payload');

      final tree = Directory('${sendDir.path}/tree');
      await Directory('${tree.path}/nested/leaf').create(recursive: true);
      final deepFile = File('${tree.path}/nested/leaf/deep.bin')
        ..writeAsBytesSync(List<int>.generate(4096, (i) => (i * 29) & 0xff));

      // 1 MiB incompressible bytes for DVZip streaming progress check.
      final dvBytes = Uint8List(1 << 20);
      var seed = 0x5eed12345678;
      for (var i = 0; i < dvBytes.length; i++) {
        seed = (seed * 1103515245 + 12345) & 0x7fffffff;
        dvBytes[i] = (seed >> 16) & 0xff;
      }
      final dvFile = File('${sendDir.path}/incompressible_dvzip.bin')
        ..writeAsBytesSync(dvBytes);

      final receiver = await AirdropReceiver.start(
        bindAddress: '::1',
        port: 0,
        computerName: 'TortureRx',
        saveDir: recvDir.path,
        autoAccept: true,
        maxReceiveBytes: 8 << 20,
        maxReceiveEntries: 64,
        maxConnections: 8,
      );

      try {
        for (final paths in [
          [fileA.path, fileB.path],
          [emptyFile.path, unicodeNfc.path, unicodeNfd.path],
          [tree.path],
        ]) {
          final res = await AirdropTransfer.sendFiles(
            address: '::1',
            port: receiver.port,
            senderName: 'TortureSender',
            paths: paths,
          );
          expect(res.status, AirdropSendStatus.delivered);
        }

        final dvTask = await AirdropTransfer.startSendFiles(
          address: '::1',
          port: receiver.port,
          receiverFlags: 0x489, // RECEIVER_FLAGS | SUPPORTS_DVZIP
          senderName: 'DvZipSender',
          paths: [dvFile.path],
        );
        final snaps = await dvTask
            .progressStream(pollInterval: const Duration(milliseconds: 10))
            .toList();
        dvTask.dispose();
        expect(snaps.last.result?.status, AirdropSendStatus.delivered);
        for (var i = 1; i < snaps.length; i++) {
          expect(snaps[i].sentBytes >= snaps[i - 1].sentBytes, isTrue);
        }

        void expectShaMatch(File src, File dst) {
          expect(dst.existsSync(), isTrue, reason: '${dst.path} missing');
          expect(
            sha256.convert(dst.readAsBytesSync()).toString(),
            sha256.convert(src.readAsBytesSync()).toString(),
          );
        }

        expectShaMatch(fileA, File('${recvDir.path}/multi_1.txt'));
        expectShaMatch(fileB, File('${recvDir.path}/multi_2.txt'));
        expectShaMatch(emptyFile, File('${recvDir.path}/zero.bin'));
        expectShaMatch(
          unicodeNfc,
          File('${recvDir.path}/caf\u00e9_\u{1f680}_\u65e5\u672c\u8a9e.txt'),
        );
        expectShaMatch(unicodeNfd, File('${recvDir.path}/cafe\u0301_nfd.txt'));
        expectShaMatch(
          deepFile,
          File('${recvDir.path}/tree/nested/leaf/deep.bin'),
        );
        expectShaMatch(
          dvFile,
          File('${recvDir.path}/incompressible_dvzip.bin'),
        );
      } finally {
        await receiver.stop();
        await recvDir.delete(recursive: true);
        await sendDir.delete(recursive: true);
      }
    },
  );
}
