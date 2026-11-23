// Shows active backend, BLE scan, BLE wake advert, Bonjour/AWDL P2P browse,
// and URL send over owly-airdrop + btleplug.
//
// From packages/airdrop_dart:
//   dart run example/airdrop_example.dart
//   dart run example/airdrop_example.dart scan
//   dart run example/airdrop_example.dart browse awdl0
//   dart run example/airdrop_example.dart browse-p2p
//   dart run example/airdrop_example.dart wake [seconds]
//   dart run example/airdrop_example.dart send-url <addr> <port> <url> [scopeId]

import 'dart:typed_data';

import 'package:airdrop_dart/airdrop_dart.dart';

Future<void> main(List<String> args) async {
  final backend = Airdrop.backend;
  print('Active backend: ${backend.name}');
  print('Native library available: ${backend.isAvailable}');
  print(
    'AirDrop transfer (owly-airdrop) supported: ${AirdropTransfer.isSupported}',
  );

  if (args.isNotEmpty && args[0] == 'browse-p2p') {
    print('Browsing _airdrop._tcp over native P2P/AWDL for 5 s...');
    final peers = await AirdropTransfer.browseP2p(
      timeout: const Duration(seconds: 5),
    );
    print('${peers.length} P2P peer(s):');
    for (final p in peers) {
      print(
        '  ${p.computerName ?? p.instance} (${p.modelName ?? p.host}) '
        '[${p.address}%${p.scopeId}]:${p.port} '
        'flags=0x${p.flags.toRadixString(16)} '
        'source=${p.direct ? 'direct' : 'mdns'}',
      );
    }
    return;
  }

  if (args.isNotEmpty && args[0] == 'wake') {
    final secs = args.length >= 2 ? (int.tryParse(args[1]) ?? 5) : 5;
    final tag = Uint8List.fromList([0x4d, 0x4d, 0x01]);
    print('Starting AirDrop v3 BLE wake advertisement for $secs s...');
    final adv = await AirdropTransfer.startBleWakeAdvert(tag: tag);
    print('BLE wake advertisement active (Apple 0x004C, TLV 0x05 v3).');
    try {
      await Future<void>.delayed(Duration(seconds: secs));
    } finally {
      await adv.stop();
      print('BLE wake advertisement stopped.');
    }
    return;
  }

  if (args.length >= 4 && args[0] == 'send-url') {
    final addr = args[1];
    final port = int.parse(args[2]);
    final url = args[3];
    final scopeId = args.length >= 5 ? int.parse(args[4]) : 0;
    print('Sending URL $url to [$addr%$scopeId]:$port...');
    final res = await AirdropTransfer.sendUrls(
      address: addr,
      scopeId: scopeId,
      port: port,
      urls: [url],
    );
    print('Result: ${res.status} ${res.reason ?? ''}');
    return;
  }

  if (args.length >= 2 && args[0] == 'browse') {
    final iface = args[1];
    final scopeId = AirdropTransfer.interfaceScopeId(iface);
    final ll = AirdropTransfer.interfaceLinkLocalIpv6(iface);
    print(
      'Browsing _airdrop._tcp on $iface (scope_id=$scopeId, ll=$ll) for 3 s...',
    );
    if (scopeId == 0) {
      print('Interface $iface not found.');
      return;
    }
    final peers = await AirdropTransfer.browseMdns(
      scopeId: scopeId,
      timeout: const Duration(seconds: 3),
    );
    print('${peers.length} mDNS peer(s):');
    for (final p in peers) {
      print(
        '  ${p.instance} (${p.host}) [${p.address}%${p.scopeId}]:${p.port} '
        'flags=0x${p.flags.toRadixString(16)}',
      );
    }
    return;
  }

  try {
    await backend.initialize();
    print('Scanner created.');
  } on AirdropException catch (e) {
    print('Scanner not created: ${e.message}');
    return;
  }

  if (args.isNotEmpty && args.first == 'scan') {
    await Airdrop.startScan();
    print('Scanning for 5 s...');
    await Future<void>.delayed(const Duration(seconds: 5));
    final devices = await Airdrop.getDevices();
    await Airdrop.stopScan();
    print('${devices.length} device(s):');
    for (final d in devices) {
      print('  $d');
      final payload = d.airdropPayload;
      if (payload != null) {
        print('    $payload');
      }
      final info = d.nearbyInfo;
      if (info != null) {
        print(
          '    NearbyInfo(activity=${info.activityLevel}, '
          'status=0x${info.statusFlags.toRadixString(16)}, '
          'data=0x${info.dataFlags.toRadixString(16)}, '
          'airdropRx=${info.airdropReceivingEnabled})',
        );
      }
    }
  }

  await Airdrop.reset();
}
