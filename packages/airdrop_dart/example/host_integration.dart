// Native host-to-host integration helper.
//
// From packages/airdrop_dart:
//   dart run example/host_integration.dart browse-p2p [timeoutSeconds]
//   dart run example/host_integration.dart receive <bind> <port> <dir> [timeoutSeconds]
//   dart run example/host_integration.dart receive-p2p <interface> <port> <dir> [timeoutSeconds]
//   dart run example/host_integration.dart send-file <addr> <port> <path> [scopeId] [flags]
//   dart run example/host_integration.dart send-p2p <nameOrInstance> <path> [timeoutSeconds]
//
// The receiver intentionally auto-accepts. Use it only on a controlled test
// network; it limits each upload to 64 MiB, 64 entries, and two connections.

import 'dart:async';
import 'dart:io';

import 'package:airdrop/airdrop.dart';

Future<void> main(List<String> args) async {
  if (args.isNotEmpty && args.first == 'browse-p2p') {
    final timeoutSeconds = args.length >= 2 ? int.parse(args[1]) : 5;
    final peers = await AirdropTransfer.browseP2p(
      timeout: Duration(seconds: timeoutSeconds),
    );
    for (final peer in peers) {
      print(
        'PEER instance=${peer.instance} host=${peer.host} '
        'address=${peer.address} scope=${peer.scopeId} port=${peer.port} '
        'flags=0x${peer.flags.toRadixString(16)} '
        'computerName=${peer.computerName ?? ''} '
        'modelName=${peer.modelName ?? ''} direct=${peer.direct}',
      );
    }
    return;
  }

  if (args.length >= 4 && args.first == 'receive') {
    await _receive(
      bindAddress: args[1],
      port: int.parse(args[2]),
      saveDir: Directory(args[3]),
      timeoutSeconds: args.length >= 5 ? int.parse(args[4]) : 30,
    );
    return;
  }

  if (args.length >= 4 && args.first == 'receive-p2p') {
    final interfaceName = args[1];
    final scopeId = AirdropTransfer.interfaceScopeId(interfaceName);
    final bindAddress = AirdropTransfer.interfaceLinkLocalIpv6(interfaceName);
    if (scopeId == 0 || bindAddress == null) {
      throw StateError(
        'interface $interfaceName has no usable IPv6 link-local address',
      );
    }
    await _receive(
      bindAddress: bindAddress,
      scopeId: scopeId,
      port: int.parse(args[2]),
      saveDir: Directory(args[3]),
      timeoutSeconds: args.length >= 5 ? int.parse(args[4]) : 30,
      registerMdns: true,
    );
    return;
  }

  if (args.length >= 4 && args.first == 'send-file') {
    final address = args[1];
    final port = int.parse(args[2]);
    final path = args[3];
    final scopeId = args.length >= 5 ? int.parse(args[4]) : 0;
    final flags = args.length >= 6 ? int.parse(args[5]) : 0x089;
    final result = await AirdropTransfer.sendFiles(
      address: address,
      scopeId: scopeId,
      port: port,
      receiverFlags: flags,
      senderName: 'DartIntegrationSender',
      paths: [path],
    );
    print('SEND_RESULT status=${result.status} reason=${result.reason ?? ''}');
    if (result.status != AirdropSendStatus.delivered) {
      throw StateError('send did not complete: ${result.status}');
    }
    return;
  }

  if (args.length >= 3 && args.first == 'send-p2p') {
    final query = args[1];
    final path = args[2];
    final timeoutSeconds = args.length >= 4 ? int.parse(args[3]) : 10;
    final peers = await AirdropTransfer.browseP2p(
      timeout: Duration(seconds: timeoutSeconds),
    );
    final match = peers.where(
      (p) =>
          p.computerName == query ||
          p.instance == query ||
          p.host == query ||
          p.address == query,
    );
    if (match.isEmpty) {
      throw StateError(
        'no P2P peer matching $query found (${peers.length} total)',
      );
    }
    final peer = match.first;
    final result = await AirdropTransfer.sendFiles(
      address: peer.address,
      scopeId: peer.scopeId,
      port: peer.port,
      receiverFlags: peer.flags,
      senderName: 'DartIntegrationSender',
      paths: [path],
    );
    print(
      'SEND_RESULT peer=${peer.computerName ?? peer.instance} '
      'port=${peer.port} status=${result.status} reason=${result.reason ?? ''}',
    );
    if (result.status != AirdropSendStatus.delivered) {
      throw StateError('send did not complete: ${result.status}');
    }
    return;
  }

  stderr.writeln(
    'Usage:\n'
    '  browse-p2p [timeoutSeconds]\n'
    '  receive <bind> <port> <dir> [timeoutSeconds]\n'
    '  receive-p2p <interface> <port> <dir> [timeoutSeconds]\n'
    '  send-file <addr> <port> <path> [scopeId] [flags]\n'
    '  send-p2p <nameOrInstance> <path> [timeoutSeconds]',
  );
  exitCode = 64;
}

Future<void> _receive({
  required String bindAddress,
  int scopeId = 0,
  required int port,
  required Directory saveDir,
  required int timeoutSeconds,
  bool registerMdns = false,
}) async {
  await saveDir.create(recursive: true);
  final receiver = await AirdropReceiver.start(
    bindAddress: bindAddress,
    scopeId: scopeId,
    port: port,
    computerName: 'DartIntegrationReceiver',
    modelName: Platform.operatingSystem,
    saveDir: saveDir.path,
    registerMdns: registerMdns,
    autoAccept: true,
    maxReceiveBytes: 64 << 20,
    maxReceiveEntries: 64,
    maxConnections: 2,
  );
  print(
    'RECEIVER_READY address=$bindAddress scope=$scopeId '
    'port=${receiver.port} p2p=$registerMdns',
  );
  try {
    final event = await receiver
        .eventsStream()
        .firstWhere(
          (event) => event.kind == 'received' || event.kind == 'failed',
        )
        .timeout(Duration(seconds: timeoutSeconds));
    print(
      'RECEIVER_RESULT kind=${event.kind} paths=${event.paths.join(',')} '
      'reason=${event.reason ?? ''}',
    );
    if (event.kind != 'received') {
      throw StateError(event.reason ?? 'receive failed');
    }
  } on TimeoutException {
    print('RECEIVER_TIMEOUT seconds=$timeoutSeconds');
    exitCode = 124;
  } finally {
    await receiver.stop();
  }
}
