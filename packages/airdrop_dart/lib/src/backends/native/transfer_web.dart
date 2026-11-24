import 'dart:typed_data';

import '../../continuity.dart';
import '../../transfer.dart';

bool get isTransferSupported => false;

int interfaceScopeId(String interfaceName) => 0;

String? interfaceLinkLocalIpv6(String interfaceName) => null;

Future<List<AirdropPeer>> browseMdns({
  required int scopeId,
  required Duration timeout,
}) async => throw UnsupportedError('AirDrop transfer is unavailable on web.');

Future<List<AirdropPeer>> browseP2p({required Duration timeout}) async =>
    throw UnsupportedError('AirDrop P2P browse is unavailable on web.');

Future<OwlyStatus> owlyStatus({required bool includeProbe}) async =>
    const OwlyStatus(
      available: false,
      lease: 0,
      peers: [],
      error: 'owlyd is unavailable on web.',
    );

Future<AirdropDiscoverInfo> discoverPeer({
  required String address,
  required int scopeId,
  required int port,
}) async => throw UnsupportedError('AirDrop transfer is unavailable on web.');

Future<AirdropSendResult> sendFiles({
  required String address,
  required int scopeId,
  required int port,
  required int receiverFlags,
  required String senderName,
  required List<String> paths,
}) async => throw UnsupportedError('AirDrop transfer is unavailable on web.');

Future<AirdropSendResult> sendUrls({
  required String address,
  required int scopeId,
  required int port,
  required String senderName,
  required List<String> urls,
}) async => throw UnsupportedError('AirDrop transfer is unavailable on web.');

Future<AirdropSendTask> startSendFiles({
  required String address,
  required int scopeId,
  required int port,
  required int receiverFlags,
  required String senderName,
  required List<String> paths,
}) async => throw UnsupportedError('AirDrop transfer is unavailable on web.');

Future<AirdropBleAdvertiser> startBleWakeAdvert({
  required Uint8List tag,
  required List<Uint8List> hashes,
}) async => throw UnsupportedError(
  'AirDrop BLE wake advertising is unavailable on web.',
);

Uint8List buildBleAdvertV3({
  required Uint8List tag,
  required List<Uint8List> hashes,
}) => encodeBleAdvertV3(tag: tag, hashes: hashes);

Future<AirdropReceiver> startReceiver({
  required String bindAddress,
  required int scopeId,
  required int port,
  required String computerName,
  required String modelName,
  required String saveDir,
  required bool registerMdns,
  required bool autoAccept,
  required int maxReceiveBytes,
  required int maxReceiveEntries,
  required int maxConnections,
}) async => throw UnsupportedError('AirDrop transfer is unavailable on web.');
