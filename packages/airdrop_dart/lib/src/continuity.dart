import 'dart:typed_data';

/// Apple company identifier used in BLE manufacturer-specific data.
const int appleCompanyId = 0x004C;

/// Continuity TLV type for AirDrop.
const int airdropType = 0x05;

/// Expected minimum length of an AirDrop Continuity TLV payload.
const int airdropPayloadLength = 18;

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

/// Normalizes an email address before computing its AirDrop contact hash
/// (trimmed and ASCII-lowercased).
String normalizeEmail(String email) => email.trim().toLowerCase();

/// Normalizes an E.164 phone number before computing its AirDrop contact hash
/// (strips `+`, spaces, punctuation, leaving ASCII digits only).
String normalizePhone(String phone) => phone.replaceAll(RegExp(r'[^0-9]'), '');

/// Extracts AirDrop-specific fields from an AirDrop Continuity TLV payload.
///
/// Supports both Apple Continuity v1 (`0x01`) and modern v3 (`0x03`):
/// - v1: bytes `0..8` are zero, byte `8` is `0x01`.
/// - v3: byte `0` is `0x40`, bytes `1..4` are the 3-byte rotating [tag], bytes
///   `4..8` are zero, byte `8` is `0x03`.
/// - Both carry four 2-byte truncated SHA-256 contact hashes at bytes `9..17`
///   and a trailing zero at byte `17`. In v3, Apple rotates the 4 hash slots
///   between adverts, so [contactHashes] exposes all four slots directly.
class AirdropPayload {
  const AirdropPayload({
    required this.raw,
    required this.version,
    this.tag,
    required this.appleIdHash,
    required this.phoneHash,
    required this.emailHash,
    required this.email2Hash,
  });

  /// Parse from a [ContinuityMessage] whose type is `0x05`.
  ///
  /// Returns `null` if the message is not AirDrop or the payload is shorter
  /// than 18 bytes.
  static AirdropPayload? fromMessage(ContinuityMessage msg) {
    if (msg.msgType != airdropType) return null;
    if (msg.payload.length < airdropPayloadLength) return null;
    final version = msg.payload[8];
    final tag = version >= 3 && msg.payload[0] == 0x40
        ? Uint8List.sublistView(msg.payload, 1, 4)
        : null;
    return AirdropPayload(
      raw: msg.payload,
      version: version,
      tag: tag,
      appleIdHash: Uint8List.sublistView(msg.payload, 9, 11),
      phoneHash: Uint8List.sublistView(msg.payload, 11, 13),
      emailHash: Uint8List.sublistView(msg.payload, 13, 15),
      email2Hash: Uint8List.sublistView(msg.payload, 15, 17),
    );
  }

  /// Parse the first AirDrop TLV record (`0x05`) directly from Apple
  /// manufacturer data (post-company-ID bytes).
  static AirdropPayload? fromManufacturerData(Uint8List data) {
    for (final msg in parseTlv(data)) {
      if (msg.isAirdrop) {
        return fromMessage(msg);
      }
    }
    return null;
  }

  final Uint8List raw;

  /// Protocol version byte at offset 8 (`0x01` or `0x03`).
  final int version;

  /// Three-byte rotating tag present in v3 (`0x03`) adverts, or `null` for v1.
  final Uint8List? tag;

  /// Hash slot 0 (bytes `9..11`; Apple ID hash in v1).
  final Uint8List appleIdHash;

  /// Hash slot 1 (bytes `11..13`; phone hash in v1).
  final Uint8List phoneHash;

  /// Hash slot 2 (bytes `13..15`; email hash in v1).
  final Uint8List emailHash;

  /// Hash slot 3 (bytes `15..17`; secondary email hash in v1).
  final Uint8List email2Hash;

  /// All four 2-byte truncated SHA-256 contact hash slots in advert order.
  List<Uint8List> get contactHashes => [
    appleIdHash,
    phoneHash,
    emailHash,
    email2Hash,
  ];

  static String _hex(Uint8List bytes) =>
      bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();

  /// Hex representation of the v3 rotating [tag], or `null` when absent.
  String? get tagHex => tag == null ? null : _hex(tag!);

  /// Hex representation of hash slot 0.
  String get appleIdHashHex => _hex(appleIdHash);

  /// Hex representation of hash slot 1.
  String get phoneHashHex => _hex(phoneHash);

  /// Hex representation of hash slot 2.
  String get emailHashHex => _hex(emailHash);

  /// Hex representation of hash slot 3.
  String get email2HashHex => _hex(email2Hash);

  @override
  String toString() {
    final tagInfo = tagHex == null ? '' : 'tag: $tagHex, ';
    return 'AirdropPayload(v$version, ${tagInfo}hashes: '
        '[$appleIdHashHex, $phoneHashHex, $emailHashHex, $email2HashHex])';
  }
}
