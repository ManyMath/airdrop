import 'dart:typed_data';

import 'backends/native/transfer_ffi.dart'
    if (dart.library.js_interop) 'backends/native/transfer_web.dart'
    as impl;

/// Outcome of an AirDrop file or URL transfer.
enum AirdropSendStatus { delivered, declined, failed, cancelled }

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

/// Result of an AirDrop transfer (`sendFiles`, `sendUrls`, or `AirdropSendTask`).
class AirdropSendResult {
  const AirdropSendResult({required this.status, this.reason});

  final AirdropSendStatus status;
  final String? reason;
}

/// Progress snapshot from a running [AirdropSendTask].
class AirdropSendProgress {
  const AirdropSendProgress({
    required this.accepted,
    required this.sentBytes,
    required this.totalBytes,
    required this.done,
    this.result,
  });

  final bool accepted;
  final int sentBytes;
  final int totalBytes;
  final bool done;
  final AirdropSendResult? result;

  double? get fraction =>
      totalBytes > 0 ? (sentBytes / totalBytes).clamp(0.0, 1.0) : null;
}

/// Cancellable, progress-reporting AirDrop file transfer handle.
abstract class AirdropSendTask {
  AirdropSendProgress poll();
  Stream<AirdropSendProgress> progressStream({
    Duration pollInterval = const Duration(milliseconds: 50),
  });
  Future<AirdropSendResult> get result;
  void cancel();
  void dispose();
}

/// Running Apple AirDrop v3 BLE wake advertiser (`0x004C`, `0x05`).
abstract class AirdropBleAdvertiser {
  Future<void> stop();
}

/// Metadata describing an offered file in an incoming `/Ask` (`request`) event.
class AirdropAskFile {
  const AirdropAskFile({
    required this.name,
    required this.fileType,
    this.size,
    required this.isDirectory,
  });

  final String name;
  final String fileType;
  final int? size;
  final bool isDirectory;
}

/// Events emitted by a running [AirdropReceiver].
class AirdropReceiveEvent {
  const AirdropReceiveEvent({
    required this.kind,
    this.id,
    this.peer,
    this.senderName,
    this.senderModel,
    this.files = const [],
    this.paths = const [],
    this.urls = const [],
    this.reason,
  });

  final String kind;
  final int? id;
  final String? peer;
  final String? senderName;
  final String? senderModel;
  final List<AirdropAskFile> files;
  final List<String> paths;
  final List<String> urls;
  final String? reason;
}

/// A running AirDrop HTTPS/mDNS receiver backed by `owly-airdrop`.
abstract class AirdropReceiver {
  int get port;
  List<AirdropReceiveEvent> pollEvents();
  Stream<AirdropReceiveEvent> eventsStream({
    Duration pollInterval = const Duration(milliseconds: 50),
  });
  bool accept(int requestId);
  bool decline(int requestId);
  Future<void> stop();

  static Future<AirdropReceiver> start({
    required String bindAddress,
    int scopeId = 0,
    int port = 8770,
    String computerName = 'DartDrop',
    String modelName = 'DartDrop',
    required String saveDir,
    bool registerMdns = false,
    bool autoAccept = true,
  }) => impl.startReceiver(
    bindAddress: bindAddress,
    scopeId: scopeId,
    port: port,
    computerName: computerName,
    modelName: modelName,
    saveDir: saveDir,
    registerMdns: registerMdns,
    autoAccept: autoAccept,
  );
}

/// High-level AirDrop discovery, BLE wake, and transfer API backed by `owly-airdrop`.
class AirdropTransfer {
  AirdropTransfer._();

  static bool get isSupported => impl.isTransferSupported;

  static int interfaceScopeId(String interfaceName) =>
      impl.interfaceScopeId(interfaceName);

  /// Returns the first IPv6 link-local address (`fe80::...`) on [interfaceName],
  /// or `null` when unavailable.
  static String? interfaceLinkLocalIpv6(String interfaceName) =>
      impl.interfaceLinkLocalIpv6(interfaceName);

  static Future<List<AirdropPeer>> browseMdns({
    required int scopeId,
    Duration timeout = const Duration(seconds: 3),
  }) => impl.browseMdns(scopeId: scopeId, timeout: timeout);

  /// Browses `_airdrop._tcp` over native peer-to-peer Wi-Fi / AWDL
  /// (macOS Bonjour P2P/AWDL rootless, Linux `awdl0`).
  static Future<List<AirdropPeer>> browseP2p({
    Duration timeout = const Duration(seconds: 3),
  }) => impl.browseP2p(timeout: timeout);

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

  /// Sends URLs to an AirDrop receiver (`POST /Ask`).
  static Future<AirdropSendResult> sendUrls({
    required String address,
    int scopeId = 0,
    int port = 8770,
    String senderName = 'DartDrop',
    required List<String> urls,
  }) => impl.sendUrls(
    address: address,
    scopeId: scopeId,
    port: port,
    senderName: senderName,
    urls: urls,
  );

  /// Starts a background file transfer offering live progress polling and cancellation.
  static Future<AirdropSendTask> startSendFiles({
    required String address,
    int scopeId = 0,
    int port = 8770,
    int receiverFlags = 0x089,
    String senderName = 'DartDrop',
    required List<String> paths,
  }) => impl.startSendFiles(
    address: address,
    scopeId: scopeId,
    port: port,
    receiverFlags: receiverFlags,
    senderName: senderName,
    paths: paths,
  );

  /// Starts advertising an Apple AirDrop v3 BLE Continuity wake beacon (`0x004C`, `0x05`).
  ///
  /// Supported natively on Linux (BlueZ `org.bluez.LEAdvertisingManager1`, connectable
  /// peripheral) and Windows (WinRT `BluetoothLEAdvertisementPublisher`, `ADV_NONCONN_IND`).
  static Future<AirdropBleAdvertiser> startBleWakeAdvert({
    required Uint8List tag,
    List<Uint8List> hashes = const [],
  }) => impl.startBleWakeAdvert(tag: tag, hashes: hashes);

  /// Builds an Apple AirDrop Continuity v3 TLV (`0x05`) via `owly-airdrop`
  /// (pure-Dart fallback on Web).
  static Uint8List buildBleAdvertV3({
    required Uint8List tag,
    List<Uint8List> hashes = const [],
  }) => impl.buildBleAdvertV3(tag: tag, hashes: hashes);
}
