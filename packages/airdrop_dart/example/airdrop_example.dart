// Shows which airdrop_dart backend is active and whether the native library
// the build hook built can be reached, then tries to create a BLE scanner.
//
// The build hook compiles native/ on the first run; rustup must be installed.
// From packages/airdrop_dart:
//   dart run example/airdrop_example.dart
//   dart run example/airdrop_example.dart scan   # scan for 5 s and list devices

import 'package:airdrop_dart/airdrop_dart.dart';

Future<void> main(List<String> args) async {
  final backend = Airdrop.backend;
  print('Active backend: ${backend.name}');
  print('Native library available: ${backend.isAvailable}');

  try {
    await backend.initialize();
    print('Scanner created.');
  } on AirdropException catch (e) {
    // No adapter, or no BlueZ over D-Bus on Linux: the library loaded, the
    // Bluetooth stack is what is missing.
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
    }
  }

  await Airdrop.reset();
}
