import 'dart:typed_data';

/// Apple company identifier used in BLE manufacturer-specific data.
const int appleCompanyId = 0x004C;

/// Continuity TLV type for AirDrop.
const int airdropType = 0x05;

/// Known Continuity TLV types for reference.
enum ContinuityType {
  airdrop(0x05),
  handoff(0x0C),
  instantHotspot(0x0D),
  nearbyInfo(0x10);

  const ContinuityType(this.value);
  final int value;

  static ContinuityType? fromByte(int byte) {
    for (final t in values) {
      if (t.value == byte) return t;
    }
    return null;
  }
}

/// A single TLV record from an Apple Continuity advertisement.
class ContinuityMessage {
  const ContinuityMessage({required this.msgType, required this.payload});

  /// The type byte (e.g. 0x05 for AirDrop, 0x10 for Nearby Info).
  final int msgType;

  /// The raw payload bytes (length determined by the L field).
  final Uint8List payload;

  /// Whether this record is an AirDrop advertisement.
  bool get isAirdrop => msgType == airdropType;

  /// Returns the known [ContinuityType] if recognized, or null.
  ContinuityType? get knownType => ContinuityType.fromByte(msgType);

  @override
  String toString() =>
      'ContinuityMessage(type: 0x${msgType.toRadixString(16).padLeft(2, '0')}, '
      'len: ${payload.length})';
}

/// Parses Apple Continuity TLV records from raw manufacturer data bytes.
///
/// The [data] should be the value bytes after the company ID (0x004C) has been
/// stripped. On native platforms, btleplug strips the company ID. On web, the
/// Web Bluetooth API's `BluetoothManufacturerDataMap` keys by company ID, so
/// the value bytes are already without the prefix.
///
/// Format per record:
///   [type: 1 byte] [length: 1 byte] [payload: `length` bytes]
///
/// Parsing stops when there are not enough bytes for a complete header or the
/// declared length exceeds remaining data (graceful handling of truncation).
List<ContinuityMessage> parseTlv(Uint8List data) {
  final messages = <ContinuityMessage>[];
  var i = 0;
  while (i + 1 < data.length) {
    final msgType = data[i];
    final length = data[i + 1];
    i += 2;
    if (i + length > data.length) {
      // Truncated record -- stop parsing.
      break;
    }
    messages.add(
      ContinuityMessage(
        msgType: msgType,
        payload: Uint8List.sublistView(data, i, i + length),
      ),
    );
    i += length;
  }
  return messages;
}

/// Returns `true` if [data] contains an AirDrop TLV record (type 0x05).
bool containsAirdrop(Uint8List data) {
  return parseTlv(data).any((m) => m.isAirdrop);
}

/// Extracts AirDrop-specific fields from an AirDrop TLV payload.
///
/// AirDrop payloads are 18 bytes and contain:
///   - bytes 0-1:  zeros / version
///   - bytes 2-9:  truncated SHA-256 hash of sender's Apple ID (first 8 bytes)
///   - bytes 10-17: truncated SHA-256 hash of sender's phone number
///
/// These are hashed and truncated so they cannot be reversed, but they can be
/// correlated across sightings of the same device.
class AirdropPayload {
  const AirdropPayload({
    required this.raw,
    required this.appleIdHash,
    required this.phoneHash,
  });

  /// Parse from a ContinuityMessage whose type is 0x05.
  ///
  /// Returns null if the payload is too short.
  static AirdropPayload? fromMessage(ContinuityMessage msg) {
    if (msg.msgType != airdropType) return null;
    if (msg.payload.length < 18) return null;
    return AirdropPayload(
      raw: msg.payload,
      appleIdHash: Uint8List.sublistView(msg.payload, 2, 10),
      phoneHash: Uint8List.sublistView(msg.payload, 10, 18),
    );
  }

  final Uint8List raw;

  /// First 8 bytes of the truncated SHA-256 of the sender's Apple ID.
  final Uint8List appleIdHash;

  /// First 8 bytes of the truncated SHA-256 of the sender's phone number.
  final Uint8List phoneHash;

  /// Hex representation of the Apple ID hash for display/correlation.
  String get appleIdHashHex =>
      appleIdHash.map((b) => b.toRadixString(16).padLeft(2, '0')).join();

  /// Hex representation of the phone hash for display/correlation.
  String get phoneHashHex =>
      phoneHash.map((b) => b.toRadixString(16).padLeft(2, '0')).join();

  @override
  String toString() =>
      'AirdropPayload(appleId: $appleIdHashHex, phone: $phoneHashHex)';
}
