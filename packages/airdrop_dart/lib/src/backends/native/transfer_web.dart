import 'dart:typed_data';

import '../../transfer.dart';

bool get isTransferSupported => false;

int interfaceScopeId(String interfaceName) => 0;

Future<List<AirdropPeer>> browseMdns({
  required int scopeId,
  required Duration timeout,
}) async => throw UnsupportedError('AirDrop transfer is unavailable on web.');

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

Uint8List buildBleAdvertV3({
  required Uint8List tag,
  required List<Uint8List> hashes,
}) => throw UnsupportedError('AirDrop transfer is unavailable on web.');

Future<AirdropReceiver> startReceiver({
  required String bindAddress,
  required int scopeId,
  required int port,
  required String computerName,
  required String modelName,
  required String saveDir,
  required bool registerMdns,
}) async => throw UnsupportedError('AirDrop transfer is unavailable on web.');
