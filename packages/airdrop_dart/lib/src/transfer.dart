import 'dart:typed_data';

import 'backends/native/transfer_ffi.dart'
    if (dart.library.js_interop) 'backends/native/transfer_web.dart'
    as impl;

/// Outcome of an AirDrop file transfer.
enum AirdropSendStatus { delivered, declined, failed }

/// An AirDrop receiver discovered via mDNS (`_airdrop._tcp`).
class AirdropPeer {
  const AirdropPeer({
    required this.instance,
    required this.host,
    required this.address,
    required this.scopeId,
    required this.port,
    required this.flags,
  });

  final String instance;
  final String host;
  final String address;
  final int scopeId;
  final int port;
  final int flags;
}

/// Information returned by an AirDrop receiver on `POST /Discover`.
class AirdropDiscoverInfo {
  const AirdropDiscoverInfo({
    required this.found,
    this.computerName,
    this.modelName,
  });

  final bool found;
  final String? computerName;
  final String? modelName;
}

/// Result of `AirdropTransfer.sendFiles`.
class AirdropSendResult {
  const AirdropSendResult({required this.status, this.reason});

  final AirdropSendStatus status;
  final String? reason;
}

/// Events emitted by a running [AirdropReceiver].
class AirdropReceiveEvent {
  const AirdropReceiveEvent({
    required this.kind,
    this.id,
    this.peer,
    this.senderName,
    this.paths = const [],
    this.urls = const [],
    this.reason,
  });

  final String kind;
  final int? id;
  final String? peer;
  final String? senderName;
  final List<String> paths;
  final List<String> urls;
  final String? reason;
}

/// A running AirDrop HTTPS/mDNS receiver backed by `owly-airdrop`.
abstract class AirdropReceiver {
  int get port;
  List<AirdropReceiveEvent> pollEvents();
  Future<void> stop();

  static Future<AirdropReceiver> start({
    required String bindAddress,
    int scopeId = 0,
    int port = 8770,
    String computerName = 'DartDrop',
    String modelName = 'DartDrop',
    required String saveDir,
    bool registerMdns = false,
  }) => impl.startReceiver(
    bindAddress: bindAddress,
    scopeId: scopeId,
    port: port,
    computerName: computerName,
    modelName: modelName,
    saveDir: saveDir,
    registerMdns: registerMdns,
  );
}

/// High-level AirDrop transfer and discovery operations backed by `owly-airdrop`.
class AirdropTransfer {
  AirdropTransfer._();

  static bool get isSupported => impl.isTransferSupported;

  static int interfaceScopeId(String interfaceName) =>
      impl.interfaceScopeId(interfaceName);

  static Future<List<AirdropPeer>> browseMdns({
    required int scopeId,
    Duration timeout = const Duration(seconds: 3),
  }) => impl.browseMdns(scopeId: scopeId, timeout: timeout);

  static Future<AirdropDiscoverInfo> discoverPeer({
    required String address,
    int scopeId = 0,
    int port = 8770,
  }) => impl.discoverPeer(address: address, scopeId: scopeId, port: port);

  static Future<AirdropSendResult> sendFiles({
    required String address,
    int scopeId = 0,
    int port = 8770,
    int receiverFlags = 0x089,
    String senderName = 'DartDrop',
    required List<String> paths,
  }) => impl.sendFiles(
    address: address,
    scopeId: scopeId,
    port: port,
    receiverFlags: receiverFlags,
    senderName: senderName,
    paths: paths,
  );

  /// Build an Apple AirDrop Continuity v3 TLV (`0x05`) via `owly-airdrop`.
  static Uint8List buildBleAdvertV3({
    required Uint8List tag,
    List<Uint8List> hashes = const [],
  }) => impl.buildBleAdvertV3(tag: tag, hashes: hashes);
}
