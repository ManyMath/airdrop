// Shows which airdrop_dart backend is active, whether the hook-built native
// library is reachable, and optionally runs a 5s BLE scan or mDNS browse.
//
// The build hook compiles native/ on the first run; rustup must be installed.
// From packages/airdrop_dart:
//   dart run example/airdrop_example.dart
//   dart run example/airdrop_example.dart scan
//   dart run example/airdrop_example.dart browse awdl0

import 'package:airdrop_dart/airdrop_dart.dart';

Future<void> main(List<String> args) async {
  final backend = Airdrop.backend;
  print('Active backend: ${backend.name}');
  print('Native library available: ${backend.isAvailable}');
  print(
    'AirDrop transfer (owly-airdrop) supported: ${AirdropTransfer.isSupported}',
  );

  if (args.length >= 2 && args[0] == 'browse') {
    final iface = args[1];
    final scopeId = AirdropTransfer.interfaceScopeId(iface);
    print('Browsing _airdrop._tcp on $iface (scope_id=$scopeId) for 3 s...');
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
      if (d.isAirdrop) {
        final payload = AirdropPayload.fromManufacturerData(d.manufacturerData);
        if (payload != null) {
          print('    $payload');
        }
      }
    }
  }

  await Airdrop.reset();
}
