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

  test('malformed AirDrop layouts are not classified as AirDrop', () {
    final unknownVersion = Uint8List.fromList([
      0x05,
      0x12,
      ...List<int>.filled(18, 0),
    ]);
    expect(containsAirdrop(unknownVersion), isFalse);
    expect(AirdropPayload.fromManufacturerData(unknownVersion), isNull);

    final badV3 = Uint8List.fromList([
      0x05,
      0x12,
      0x40,
      1,
      2,
      3,
      0,
      0,
      0,
      0,
      3,
      ...List<int>.filled(8, 0),
      1,
    ]);
    expect(containsAirdrop(badV3), isFalse);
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
    expect(payload.isAnonymous, isFalse);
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

  test(
    'normalizeEmail, normalizePhone, SHA-256 contact hashes, and encodeBleAdvertV3',
    () {
      expect(normalizeEmail('  User@Example.COM  '), 'user@example.com');
      expect(normalizePhone('+1 (555) 123-4567'), '15551234567');

      final emailHash = computeEmailHash('  User@Example.COM ');
      final phoneHash = computePhoneHash('+1 (555) 123-4567');
      expect(emailHash, hasLength(2));
      expect(phoneHash, hasLength(2));
      expect(emailHash, computeContactHash('user@example.com'));
      expect(phoneHash, computeContactHash('15551234567'));

      final anon = AirdropPayload.fromManufacturerData(
        encodeBleAdvertV3(tag: Uint8List.fromList([0x01, 0x02, 0x03])),
      )!;
      expect(anon.isAnonymous, isTrue);

      final encoded = encodeBleAdvertV3(
        tag: Uint8List.fromList([0xca, 0xfe, 0x01]),
        hashes: [emailHash, phoneHash],
      );
      final decoded = AirdropPayload.fromManufacturerData(encoded)!;
      expect(decoded.version, 3);
      expect(decoded.tagHex, 'cafe01');
      expect(decoded.isAnonymous, isFalse);
      expect(decoded.matchesHash(emailHash), isTrue);
      expect(decoded.matchesEmail('user@example.com'), isTrue);
      expect(decoded.matchesPhone('15551234567'), isTrue);
      expect(decoded.matchesEmail('other@example.com'), isFalse);

      expect(
        () => encodeBleAdvertV3(tag: Uint8List.fromList([0x01, 0x02])),
        throwsArgumentError,
      );
    },
  );

  test(
    'NearbyInfo, ProximityPairing, NearbyAction, IBeacon decoders & BleDevice getters',
    () {
      final data = Uint8List.fromList([
        // Nearby Info (0x10): len 5
        0x10, 0x05, 0x5b, 0xe4, 0xaa, 0xbb, 0xcc,
        // Proximity Pairing (0x07): len 6
        0x07, 0x06, 0x01, 0x20, 0x14, 0x55, 0x99, 0x88,
        // Nearby Action (0x0F): len 5
        0x0f, 0x05, 0xc0, 0x09, 0x11, 0x22, 0x33,
        // iBeacon (0x02): len 21
        0x02, 0x15,
        0x11, 0x22, 0x33, 0x44,
        0x55, 0x66,
        0x77, 0x88,
        0x99, 0xaa,
        0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00,
        0x00, 0x01, // major 1
        0x00, 0x02, // minor 2
        0xc5, // -59 dBm signed int8
      ]);

      expect(ContinuityType.fromByte(0x02), ContinuityType.iBeacon);
      expect(ContinuityType.fromByte(0x07), ContinuityType.proximityPairing);
      expect(ContinuityType.fromByte(0x0f), ContinuityType.nearbyAction);
      expect(ContinuityType.fromByte(0x12), ContinuityType.findMy);

      final ni = NearbyInfoPayload.fromManufacturerData(data)!;
      expect(ni.activityLevel, 0x0b);
      expect(ni.statusFlags, 0x05);
      expect(ni.actionFlags, ni.statusFlags);
      expect(ni.primaryDevice, isTrue);
      expect(ni.airdropReceivingEnabled, isTrue);
      expect(ni.wifiEnabled, isTrue);
      expect(ni.watchLocked, isTrue);
      expect(ni.watchAutoUnlock, isTrue);
      expect(ni.autoUnlockEnabled, isTrue);
      expect(ni.authTagHex, 'aabbcc');

      final noAirdrop = NearbyInfoPayload.fromMessage(
        ContinuityMessage(
          msgType: ContinuityType.nearbyInfo.value,
          payload: Uint8List.fromList([0x0c, 0x40]),
        ),
      )!;
      expect(noAirdrop.airdropReceivingEnabled, isFalse);
      expect(noAirdrop.watchAutoUnlock, isTrue);

      final pp = ProximityPairingPayload.fromManufacturerData(data)!;
      expect(pp.prefix, 0x01);
      expect(pp.deviceModel, 0x2014);
      expect(pp.status, 0x55);
      expect(pp.batteryBytes, Uint8List.fromList([0x99, 0x88]));

      final na = NearbyActionPayload.fromManufacturerData(data)!;
      expect(na.flags, 0xc0);
      expect(na.actionType, 0x09);
      expect(na.authTag, Uint8List.fromList([0x11, 0x22, 0x33]));

      final ib = IBeaconPayload.fromManufacturerData(data)!;
      expect(ib.uuid, '11223344-5566-7788-99aa-bbccddeeff00');
      expect(ib.major, 1);
      expect(ib.minor, 2);
      expect(ib.txPower, -59);

      final device = BleDevice(id: 'dev-1', manufacturerData: data);
      expect(device.continuityMessages, hasLength(4));
      expect(device.airdropPayload, isNull);
      expect(device.nearbyInfo?.authTagHex, 'aabbcc');
    },
  );
}
