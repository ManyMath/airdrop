import 'dart:typed_data';

class BleDevice {
  BleDevice({
    required this.id,
    this.name,
    this.rssi = 0,
    this.isAirdrop = false,
    Uint8List? manufacturerData,
  }) : manufacturerData = manufacturerData ?? Uint8List(0);

  final String id;
  final String? name;
  final int rssi;
  final bool isAirdrop;
  final Uint8List manufacturerData;

  @override
  String toString() =>
      'BleDevice(id: $id, name: $name, rssi: $rssi, airdrop: $isAirdrop)';
}
