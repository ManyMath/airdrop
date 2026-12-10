import 'dart:typed_data';

import 'continuity.dart';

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

  /// Raw nearby advertisement bytes. These may contain brute-forceable AirDrop
  /// contact hashes; do not log or persist them with [id], [name], or location.
  final Uint8List manufacturerData;

  /// All parsed Apple Continuity TLV records in [manufacturerData].
  List<ContinuityMessage> get continuityMessages => parseTlv(manufacturerData);

  /// Parsed AirDrop (`0x05`) record, or `null` if absent.
  AirdropPayload? get airdropPayload =>
      AirdropPayload.fromManufacturerData(manufacturerData);

  /// Parsed Nearby Info (`0x10`) record, or `null` if absent.
  NearbyInfoPayload? get nearbyInfo =>
      NearbyInfoPayload.fromManufacturerData(manufacturerData);

  @override
  String toString() =>
      'BleDevice(id: $id, name: $name, rssi: $rssi, airdrop: $isAirdrop)';
}
