import 'dart:convert';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';

/// Apple company identifier used in BLE manufacturer-specific data.
const int appleCompanyId = 0x004C;

/// Continuity TLV type for AirDrop.
const int airdropType = 0x05;

/// Expected minimum length of an AirDrop Continuity TLV payload.
const int airdropPayloadLength = 18;

/// Known Apple Continuity TLV types.
enum ContinuityType {
  iBeacon(0x02),
  airPrint(0x03),
  airdrop(0x05),
  homeKit(0x06),
  proximityPairing(0x07),
  heySiri(0x08),
  airPlayTarget(0x09),
  airPlaySource(0x0A),
  handoff(0x0C),
  instantHotspot(0x0D),
  tetheringSource(0x0E),
  nearbyAction(0x0F),
  nearbyInfo(0x10),
  findMy(0x12);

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
///   `[type: 1 byte] [length: 1 byte] [payload: length bytes]`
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

ContinuityMessage? _firstMessageOfType(Uint8List data, int msgType) {
  for (final msg in parseTlv(data)) {
    if (msg.msgType == msgType) return msg;
  }
  return null;
}

/// Returns `true` if [data] contains a structurally valid AirDrop v1/v3 record.
bool containsAirdrop(Uint8List data) {
  final message = _firstMessageOfType(data, airdropType);
  return message != null && AirdropPayload.fromMessage(message) != null;
}

/// Normalizes an email address before computing its AirDrop contact hash
/// (trimmed and ASCII-lowercased).
String normalizeEmail(String email) => email.trim().toLowerCase();

/// Normalizes an E.164 phone number before computing its AirDrop contact hash
/// (strips `+`, spaces, punctuation, leaving ASCII digits only).
String normalizePhone(String phone) => phone.replaceAll(RegExp(r'[^0-9]'), '');

/// Computes the 2-byte truncated SHA-256 contact hash used by Apple AirDrop BLE
/// advertisements (`0x05`). Works in both Dart VM and Web.
///
/// This hash is a privacy-sensitive, brute-forceable hint, not authentication.
/// Do not log or retain it alongside device identifiers or location context.
Uint8List computeContactHash(String identifier) {
  final digest = sha256.convert(utf8.encode(identifier));
  return Uint8List.fromList(digest.bytes.sublist(0, 2));
}

/// Computes the 2-byte AirDrop contact hash for a normalized [email].
Uint8List computeEmailHash(String email) =>
    computeContactHash(normalizeEmail(email));

/// Computes the 2-byte AirDrop contact hash for a normalized [phone].
Uint8List computePhoneHash(String phone) =>
    computeContactHash(normalizePhone(phone));

/// Pure-Dart encoder for a 20-byte Apple AirDrop v3 BLE Continuity TLV (`0x05`).
///
/// Produces the exact wire format emitted by `owly-airdrop` without requiring
/// native FFI (usable in Flutter Web as well as Dart/Flutter native targets).
Uint8List encodeBleAdvertV3({
  required Uint8List tag,
  List<Uint8List> hashes = const [],
}) {
  if (tag.length != 3) {
    throw ArgumentError.value(tag.length, 'tag', 'must be 3 bytes');
  }
  final out = Uint8List(20);
  out[0] = airdropType;
  out[1] = airdropPayloadLength;
  out[2] = 0x40;
  out.setRange(3, 6, tag);
  // Bytes 6..10 remain zero.
  out[10] = 0x03;
  final count = hashes.length > 4 ? 4 : hashes.length;
  for (var i = 0; i < count; i++) {
    final h = hashes[i];
    if (h.length != 2) {
      throw ArgumentError.value(
        h.length,
        'hashes[$i]',
        'each contact hash must be 2 bytes',
      );
    }
    out[11 + i * 2] = h[0];
    out[11 + i * 2 + 1] = h[1];
  }
  // Trailing byte 19 remains zero.
  return out;
}

String _hex(Uint8List bytes) =>
    bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();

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
  static AirdropPayload? fromMessage(ContinuityMessage msg) {
    if (msg.msgType != airdropType) return null;
    if (msg.payload.length < airdropPayloadLength) return null;
    final version = msg.payload[8];
    final reservedTailIsZero = msg.payload[17] == 0;
    final validV1 =
        version == 1 &&
        msg.payload.sublist(0, 8).every((byte) => byte == 0) &&
        reservedTailIsZero;
    final validV3 =
        version == 3 &&
        msg.payload[0] == 0x40 &&
        msg.payload.sublist(4, 8).every((byte) => byte == 0) &&
        reservedTailIsZero;
    if (!validV1 && !validV3) return null;
    final tag = version == 3 ? Uint8List.sublistView(msg.payload, 1, 4) : null;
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
    final msg = _firstMessageOfType(data, airdropType);
    return msg == null ? null : fromMessage(msg);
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
  /// These values are brute-forceable and must not be treated as identity.
  List<Uint8List> get contactHashes => [
    appleIdHash,
    phoneHash,
    emailHash,
    email2Hash,
  ];

  /// `true` when all four contact hash slots are zero ("Receiving Off" /Everyone probe).
  bool get isAnonymous =>
      contactHashes.every((slot) => slot[0] == 0 && slot[1] == 0);

  /// `true` if any of the four hash slots equals [twoByteHash].
  /// A match is only a discovery hint, never proof of the peer's identity.
  bool matchesHash(Uint8List twoByteHash) {
    if (twoByteHash.length != 2) {
      throw ArgumentError.value(
        twoByteHash.length,
        'twoByteHash',
        'must be 2 bytes',
      );
    }
    return contactHashes.any(
      (slot) => slot[0] == twoByteHash[0] && slot[1] == twoByteHash[1],
    );
  }

  /// `true` if any hash slot matches the normalized [email].
  /// A match is not authentication and may collide or be brute-forced.
  bool matchesEmail(String email) => matchesHash(computeEmailHash(email));

  /// `true` if any hash slot matches the normalized [phone].
  /// A match is not authentication and may collide or be brute-forced.
  bool matchesPhone(String phone) => matchesHash(computePhoneHash(phone));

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
    return 'AirdropPayload(v$version, ${tagInfo}hashes: <redacted>)';
  }
}

/// Decoded Apple Nearby Info (`0x10`) Continuity record.
class NearbyInfoPayload {
  const NearbyInfoPayload({
    required this.raw,
    required this.actionCode,
    required this.dataFlags,
    this.authTag,
  });

  static NearbyInfoPayload? fromMessage(ContinuityMessage msg) {
    if (msg.msgType != ContinuityType.nearbyInfo.value) return null;
    if (msg.payload.length < 2) return null;
    return NearbyInfoPayload(
      raw: msg.payload,
      actionCode: msg.payload[0],
      dataFlags: msg.payload[1],
      authTag: msg.payload.length >= 5
          ? Uint8List.sublistView(msg.payload, 2, 5)
          : null,
    );
  }

  static NearbyInfoPayload? fromManufacturerData(Uint8List data) {
    final msg = _firstMessageOfType(data, ContinuityType.nearbyInfo.value);
    return msg == null ? null : fromMessage(msg);
  }

  final Uint8List raw;
  final int actionCode;
  final int dataFlags;
  final Uint8List? authTag;

  int get activityLevel => actionCode & 0x0F;
  int get statusFlags => (actionCode >> 4) & 0x0F;

  /// Backwards-compatible alias for [statusFlags].
  int get actionFlags => statusFlags;

  bool get primaryDevice => (statusFlags & 0x01) != 0;
  bool get airdropReceivingEnabled => (statusFlags & 0x04) != 0;
  bool get wifiEnabled => (dataFlags & 0x04) != 0;
  bool get watchLocked => (dataFlags & 0x20) != 0;
  bool get watchAutoUnlock => (dataFlags & 0x40) != 0;
  bool get autoUnlockEnabled => (dataFlags & 0x80) != 0;
  String? get authTagHex => authTag == null ? null : _hex(authTag!);
}

/// Decoded Apple Proximity Pairing (`0x07`) Continuity record (AirPods/Beats).
class ProximityPairingPayload {
  const ProximityPairingPayload({
    required this.raw,
    required this.prefix,
    required this.deviceModel,
    required this.status,
    required this.batteryBytes,
  });

  static ProximityPairingPayload? fromMessage(ContinuityMessage msg) {
    if (msg.msgType != ContinuityType.proximityPairing.value) return null;
    if (msg.payload.length < 5) return null;
    return ProximityPairingPayload(
      raw: msg.payload,
      prefix: msg.payload[0],
      deviceModel: (msg.payload[1] << 8) | msg.payload[2],
      status: msg.payload[3],
      batteryBytes: Uint8List.sublistView(msg.payload, 4),
    );
  }

  static ProximityPairingPayload? fromManufacturerData(Uint8List data) {
    final msg = _firstMessageOfType(
      data,
      ContinuityType.proximityPairing.value,
    );
    return msg == null ? null : fromMessage(msg);
  }

  final Uint8List raw;
  final int prefix;
  final int deviceModel;
  final int status;
  final Uint8List batteryBytes;
}

/// Decoded Apple Nearby Action (`0x0F`) Continuity record.
class NearbyActionPayload {
  const NearbyActionPayload({
    required this.raw,
    required this.flags,
    required this.actionType,
    this.authTag,
  });

  static NearbyActionPayload? fromMessage(ContinuityMessage msg) {
    if (msg.msgType != ContinuityType.nearbyAction.value) return null;
    if (msg.payload.length < 2) return null;
    return NearbyActionPayload(
      raw: msg.payload,
      flags: msg.payload[0],
      actionType: msg.payload[1],
      authTag: msg.payload.length >= 5
          ? Uint8List.sublistView(msg.payload, 2, 5)
          : null,
    );
  }

  static NearbyActionPayload? fromManufacturerData(Uint8List data) {
    final msg = _firstMessageOfType(data, ContinuityType.nearbyAction.value);
    return msg == null ? null : fromMessage(msg);
  }

  final Uint8List raw;
  final int flags;
  final int actionType;
  final Uint8List? authTag;
}

/// Decoded Apple iBeacon (`0x02`) Continuity record.
class IBeaconPayload {
  const IBeaconPayload({
    required this.raw,
    required this.uuid,
    required this.major,
    required this.minor,
    required this.txPower,
  });

  static IBeaconPayload? fromMessage(ContinuityMessage msg) {
    if (msg.msgType != ContinuityType.iBeacon.value) return null;
    if (msg.payload.length < 21) return null;
    final p = msg.payload;
    final h = _hex(Uint8List.sublistView(p, 0, 16));
    final uuid =
        '${h.substring(0, 8)}-${h.substring(8, 12)}-${h.substring(12, 16)}-'
        '${h.substring(16, 20)}-${h.substring(20, 32)}';
    return IBeaconPayload(
      raw: p,
      uuid: uuid,
      major: (p[16] << 8) | p[17],
      minor: (p[18] << 8) | p[19],
      txPower: p[20].toSigned(8),
    );
  }

  static IBeaconPayload? fromManufacturerData(Uint8List data) {
    final msg = _firstMessageOfType(data, ContinuityType.iBeacon.value);
    return msg == null ? null : fromMessage(msg);
  }

  final Uint8List raw;
  final String uuid;
  final int major;
  final int minor;
  final int txPower;
}
