import 'package:flutter/material.dart';
import 'package:airdrop_flutter/airdrop_flutter.dart';

void main() {
  runApp(const AirdropApp());
}

class AirdropApp extends StatefulWidget {
  const AirdropApp({super.key});

  @override
  State<AirdropApp> createState() => _AirdropAppState();
}

class _AirdropAppState extends State<AirdropApp> {
  String _backend = '...';
  bool _scanning = false;
  List<BleDevice> _devices = [];

  @override
  void initState() {
    super.initState();
    AirdropFlutter.ensureInitialized().then((name) {
      if (mounted) setState(() => _backend = name);
    });
  }

  Future<void> _toggleScan() async {
    if (_scanning) {
      await Airdrop.stopScan();
      setState(() => _scanning = false);
    } else {
      await Airdrop.startScan();
      setState(() => _scanning = true);
      _poll();
    }
  }

  Future<void> _poll() async {
    while (_scanning && mounted) {
      final devices = await Airdrop.getDevices();
      if (mounted) setState(() => _devices = devices);
      await Future<void>.delayed(const Duration(seconds: 1));
    }
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      home: Scaffold(
        appBar: AppBar(title: const Text('airdrop_flutter example')),
        body: Column(
          children: [
            Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                children: [
                  Text('Backend: $_backend'),
                  const SizedBox(height: 8),
                  ElevatedButton(
                    onPressed: _toggleScan,
                    child: Text(_scanning ? 'Stop Scan' : 'Start Scan'),
                  ),
                ],
              ),
            ),
            Expanded(
              child: ListView.builder(
                itemCount: _devices.length,
                itemBuilder: (context, index) {
                  final device = _devices[index];
                  return ListTile(
                    leading: Icon(
                      device.isAirdrop ? Icons.airplanemode_active : Icons.bluetooth,
                      color: device.isAirdrop ? Colors.blue : Colors.grey,
                    ),
                    title: Text(device.name ?? 'Unknown'),
                    subtitle: Text('${device.id}\nRSSI: ${device.rssi}'),
                    isThreeLine: true,
                  );
                },
              ),
            ),
          ],
        ),
      ),
    );
  }
}
