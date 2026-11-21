import 'dart:typed_data';

import 'package:airdrop_dart/airdrop_dart.dart';
import 'package:test/test.dart';

void main() {
  test('parseTlv decodes single and chained records', () {
    final data = Uint8List.fromList([
      0x10, 0x02, 0x03, 0x04, // Nearby Info (2 bytes)
      0x05, 0x12, // AirDrop v1 (18 bytes)
      0, 0, 0, 0, 0, 0, 0, 0,
      0x01,
      0xaa, 0xbb,
      0xcc, 0xdd,
      0xee, 0xff,
      0x11, 0x22,
      0x00,
    ]);

    final msgs = parseTlv(data);
    expect(msgs, hasLength(2));
    expect(msgs[0].knownType, ContinuityType.nearbyInfo);
    expect(msgs[0].isAirdrop, isFalse);
    expect(msgs[1].knownType, ContinuityType.airdrop);
    expect(msgs[1].isAirdrop, isTrue);
    expect(containsAirdrop(data), isTrue);
  });

  test('parseTlv stops gracefully on truncated records', () {
    final truncatedHeader = Uint8List.fromList([0x10]);
    expect(parseTlv(truncatedHeader), isEmpty);

    final truncatedPayload = Uint8List.fromList([
      0x10,
      0x01,
      0x07,
      0x05,
      0x12,
      0x00,
      0x00,
    ]);
    final msgs = parseTlv(truncatedPayload);
    expect(msgs, hasLength(1));
    expect(msgs[0].msgType, 0x10);
    expect(containsAirdrop(truncatedPayload), isFalse);
  });

  test('AirdropPayload decodes v1 payload hashes', () {
    final tlv = Uint8List.fromList([
      0x05, 0x12,
      0, 0, 0, 0, 0, 0, 0, 0, // bytes 0..8
      0x01, // byte 8: v1
      0xab, 0xcd,
      0x12, 0x34,
      0x56, 0x78,
      0x9a, 0xbc,
      0x00,
    ]);

    final payload = AirdropPayload.fromManufacturerData(tlv);
    expect(payload, isNotNull);
    expect(payload!.version, 1);
    expect(payload.tag, isNull);
    expect(payload.tagHex, isNull);
    expect(payload.appleIdHashHex, 'abcd');
    expect(payload.phoneHashHex, '1234');
    expect(payload.emailHashHex, '5678');
    expect(payload.email2HashHex, '9abc');
    expect(payload.contactHashes, hasLength(4));
  });

  test('AirdropPayload decodes modern v3 payload with 0x40 + rotating tag', () {
    final tlv = Uint8List.fromList([
      0x05, 0x12,
      0x40, 0xa1, 0xb2, 0xc3, 0, 0, 0, 0, // v3 header + 3-byte tag
      0x03, // byte 8: v3
      0x01, 0x02,
      0x03, 0x04,
      0x05, 0x06,
      0x07, 0x08,
      0x00,
    ]);

    final payload = AirdropPayload.fromManufacturerData(tlv);
    expect(payload, isNotNull);
    expect(payload!.version, 3);
    expect(payload.tag, Uint8List.fromList([0xa1, 0xb2, 0xc3]));
    expect(payload.tagHex, 'a1b2c3');
    expect(payload.contactHashes.map((h) => h.toList()).toList(), [
      [0x01, 0x02],
      [0x03, 0x04],
      [0x05, 0x06],
      [0x07, 0x08],
    ]);
  });

  test('AirdropPayload returns null when short or non-airdrop', () {
    final shortMsg = ContinuityMessage(
      msgType: airdropType,
      payload: Uint8List(17),
    );
    expect(AirdropPayload.fromMessage(shortMsg), isNull);

    final wrongType = ContinuityMessage(msgType: 0x10, payload: Uint8List(18));
    expect(AirdropPayload.fromMessage(wrongType), isNull);
  });

  test('normalizeEmail and normalizePhone match Apple hashing inputs', () {
    expect(normalizeEmail('  User@Example.COM  '), 'user@example.com');
    expect(normalizePhone('+1 (555) 123-4567'), '15551234567');
  });
}
