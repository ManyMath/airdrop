import 'dart:convert';
import 'dart:typed_data';

import 'backends/native/transfer_ffi.dart'
    if (dart.library.js_interop) 'backends/native/transfer_web.dart'
    as impl;

const int _maxReceiverConnections = 1024;
const int _maxReceiveEntries = 4096;
const int _maxPeerTextCharacters = 256;
const int _maxOfferItems = 1024;
const int _maxUrlBytes = 8 << 10;
const int _maxUrlOfferBytes = 64 << 10;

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
    this.computerName,
    this.modelName,
    this.direct = false,
  });

  /// Untrusted peer-provided label, stripped of control/bidi characters and
  /// capped at 256 characters. Still render it with normal UI escaping.
  final String instance;

  /// Untrusted peer-provided host label, sanitized and length-bounded.
  final String host;
  final String address;
  final int scopeId;
  final int port;
  final int flags;

  /// Untrusted name returned by the receiver's `POST /Discover`, sanitized and
  /// length-bounded. It is a display hint, not authenticated identity.
  final String? computerName;

  /// Untrusted model returned by `POST /Discover`, sanitized and length-bounded.
  final String? modelName;

  /// Whether this peer was found through the AWDL route-table fallback rather
  /// than a resolved `_airdrop._tcp` service.
  final bool direct;
}

/// MDNS-7 announcement burst parameters reported by `owlyd`.
class OwlyAnnounce {
  const OwlyAnnounce({
    required this.count,
    required this.intervalUs,
    required this.pauseUs,
  });

  final int count;
  final int intervalUs;
  final int pauseUs;
}

/// Active AWDL link metadata exposed by `owlyd`.
class OwlyLink {
  const OwlyLink({
    required this.interfaceName,
    required this.index,
    required this.mac,
    required this.address,
    this.announce,
  });

  final String interfaceName;
  final int index;
  final String mac;
  final String address;
  final OwlyAnnounce? announce;
}

/// An AWDL peer reported by `owlyd` (`Peers` D-Bus property).
class OwlyPeer {
  const OwlyPeer({
    required this.mac,
    required this.address,
    this.rssi,
    this.port,
  });

  final String mac;
  final String address;
  final int? rssi;

  /// Randomized AirDrop TCP port advertised in Service Response TLV type 2,
  /// or `null` when the peer uses Apple's default port `8770`.
  final int? port;
}

/// Snapshot of Linux `owlyd` status, active lease/link, and AWDL peers.
class OwlyStatus {
  const OwlyStatus({
    required this.available,
    this.state,
    required this.lease,
    this.link,
    required this.peers,
    this.probe,
    this.error,
  });

  final bool available;
  final String? state;
  final int lease;
  final OwlyLink? link;
  final List<OwlyPeer> peers;
  final Map<String, dynamic>? probe;
  final String? error;
}

/// Information returned by an AirDrop receiver on `POST /Discover`.
class AirdropDiscoverInfo {
  const AirdropDiscoverInfo({
    required this.found,
    this.computerName,
    this.modelName,
  });

  final bool found;

  /// Sanitized, length-bounded peer claim; not authenticated identity.
  final String? computerName;

  /// Sanitized, length-bounded peer claim; not authenticated identity.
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
///
/// Android hosts require the Kotlin bridge and Bluetooth permissions described
/// in `android/README.md`. The Android implementation emits only the BLE
/// discovery/wake signal; it does not provide an AWDL transfer transport.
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

  /// Sender-controlled file name, stripped of control/bidi characters and
  /// length-bounded. Still use normal UI escaping when displaying it.
  final String name;

  /// Sender-controlled type hint, sanitized and length-bounded.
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

  /// Event type. `requestRejected` means native limits rejected an offer before
  /// it could be accepted or retained. `queueOverflow` reports evicted older
  /// events, and `eventDropped` replaces one event too large to retain. [reason]
  /// explains the applicable limit.
  final String kind;
  final int? id;
  final String? peer;

  /// Sanitized, length-bounded sender claim; not authenticated identity.
  final String? senderName;

  /// Sanitized, length-bounded sender claim; not authenticated identity.
  final String? senderModel;
  final List<AirdropAskFile> files;
  final List<String> paths;

  /// Untrusted sender-controlled URLs. Never open one without an explicit user
  /// action and scheme/policy validation.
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

    /// Unsafe for reachable interfaces unless the caller intentionally runs an
    /// unattended inbox. The consent-safe default requires [accept] or [decline].
    bool autoAccept = false,

    /// Maximum compressed and extracted bytes accepted for one upload.
    int maxReceiveBytes = 1 << 30,

    /// Maximum archive entries accepted for one upload (at most 4096).
    int maxReceiveEntries = 1024,

    /// Maximum concurrent receiver connections (at most 1024).
    int maxConnections = 8,
  }) {
    _checkNoNul(bindAddress, 'bindAddress');
    _checkPeerLabel(computerName, 'computerName');
    _checkPeerLabel(modelName, 'modelName', allowEmpty: true);
    _checkNoNul(saveDir, 'saveDir');
    _checkUnsigned32(scopeId, 'scopeId');
    _checkPort(port, allowZero: true);
    _checkPositiveSafeInt(maxReceiveBytes, 'maxReceiveBytes');
    _checkRange(maxReceiveEntries, 1, _maxReceiveEntries, 'maxReceiveEntries');
    _checkRange(maxConnections, 1, _maxReceiverConnections, 'maxConnections');
    return impl.startReceiver(
      bindAddress: bindAddress,
      scopeId: scopeId,
      port: port,
      computerName: computerName,
      modelName: modelName,
      saveDir: saveDir,
      registerMdns: registerMdns,
      autoAccept: autoAccept,
      maxReceiveBytes: maxReceiveBytes,
      maxReceiveEntries: maxReceiveEntries,
      maxConnections: maxConnections,
    );
  }
}

/// High-level AirDrop discovery, BLE wake, and transfer API backed by `owly-airdrop`.
class AirdropTransfer {
  AirdropTransfer._();

  static bool get isSupported => impl.isTransferSupported;

  static int interfaceScopeId(String interfaceName) {
    if (interfaceName.isEmpty) {
      throw ArgumentError.value(
        interfaceName,
        'interfaceName',
        'must not be empty',
      );
    }
    _checkNoNul(interfaceName, 'interfaceName');
    return impl.interfaceScopeId(interfaceName);
  }

  /// Returns the first IPv6 link-local address (`fe80::...`) on [interfaceName],
  /// or `null` when unavailable.
  static String? interfaceLinkLocalIpv6(String interfaceName) {
    if (interfaceName.isEmpty) {
      throw ArgumentError.value(
        interfaceName,
        'interfaceName',
        'must not be empty',
      );
    }
    _checkNoNul(interfaceName, 'interfaceName');
    return impl.interfaceLinkLocalIpv6(interfaceName);
  }

  static Future<List<AirdropPeer>> browseMdns({
    required int scopeId,
    Duration timeout = const Duration(seconds: 3),
  }) {
    _checkUnsigned32(scopeId, 'scopeId');
    return impl.browseMdns(scopeId: scopeId, timeout: timeout);
  }

  /// Discovers AirDrop receivers over native peer-to-peer Wi-Fi / AWDL.
  ///
  /// macOS combines Bonjour P2P browsing with direct `/Discover` probes of
  /// native `awdl0` peers, because current Apple receivers may be present on
  /// AWDL without a resolvable `_airdrop._tcp` instance. Linux browses mDNS on
  /// the `awdl0` supplied by Owly, and Windows browses mDNS on the `awdl0`
  /// virtual interface exposed by `owly-userspace`'s Wintun bridge.
  static Future<List<AirdropPeer>> browseP2p({
    Duration timeout = const Duration(seconds: 3),
  }) => impl.browseP2p(timeout: timeout);

  static Future<AirdropDiscoverInfo> discoverPeer({
    required String address,
    int scopeId = 0,
    int port = 8770,
  }) {
    _checkNoNul(address, 'address');
    _checkUnsigned32(scopeId, 'scopeId');
    _checkPort(port);
    return impl.discoverPeer(address: address, scopeId: scopeId, port: port);
  }

  static Future<AirdropSendResult> sendFiles({
    required String address,
    int scopeId = 0,
    int port = 8770,
    int receiverFlags = 0x089,
    String senderName = 'DartDrop',
    required List<String> paths,
  }) {
    _checkNoNul(address, 'address');
    _checkPeerLabel(senderName, 'senderName');
    _checkTarget(scopeId, port, receiverFlags);
    if (paths.isEmpty) {
      throw ArgumentError.value(paths, 'paths', 'must not be empty');
    }
    if (paths.length > _maxOfferItems) {
      throw RangeError.range(paths.length, 1, _maxOfferItems, 'paths.length');
    }
    return impl.sendFiles(
      address: address,
      scopeId: scopeId,
      port: port,
      receiverFlags: receiverFlags,
      senderName: senderName,
      paths: paths,
    );
  }

  /// Sends URLs to an AirDrop receiver (`POST /Ask`).
  static Future<AirdropSendResult> sendUrls({
    required String address,
    int scopeId = 0,
    int port = 8770,
    String senderName = 'DartDrop',
    required List<String> urls,
  }) {
    _checkNoNul(address, 'address');
    _checkPeerLabel(senderName, 'senderName');
    _checkUnsigned32(scopeId, 'scopeId');
    _checkPort(port);
    if (urls.isEmpty) {
      throw ArgumentError.value(urls, 'urls', 'must not be empty');
    }
    _checkUrls(urls);
    return impl.sendUrls(
      address: address,
      scopeId: scopeId,
      port: port,
      senderName: senderName,
      urls: urls,
    );
  }

  /// Starts a background file transfer offering live progress polling and cancellation.
  static Future<AirdropSendTask> startSendFiles({
    required String address,
    int scopeId = 0,
    int port = 8770,
    int receiverFlags = 0x089,
    String senderName = 'DartDrop',
    required List<String> paths,
  }) {
    _checkNoNul(address, 'address');
    _checkPeerLabel(senderName, 'senderName');
    _checkTarget(scopeId, port, receiverFlags);
    if (paths.isEmpty) {
      throw ArgumentError.value(paths, 'paths', 'must not be empty');
    }
    if (paths.length > _maxOfferItems) {
      throw RangeError.range(paths.length, 1, _maxOfferItems, 'paths.length');
    }
    return impl.startSendFiles(
      address: address,
      scopeId: scopeId,
      port: port,
      receiverFlags: receiverFlags,
      senderName: senderName,
      paths: paths,
    );
  }

  /// Starts advertising an Apple AirDrop v3 BLE Continuity wake beacon (`0x004C`, `0x05`).
  ///
  /// Supported natively on Android (`BluetoothLeAdvertiser`), Linux (BlueZ
  /// `org.bluez.LEAdvertisingManager1`, connectable peripheral), and Windows
  /// (WinRT `BluetoothLEAdvertisementPublisher`, `ADV_NONCONN_IND`).
  ///
  /// Throws an `AirdropException` if the advertisement can't be started. On
  /// Android and Windows this can take up to 5 s.
  ///
  /// [hashes] are broadcast 16-bit contact hints that can be brute-forced.
  /// Prefer the anonymous default, and never use a hash match as authentication.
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

  /// Queries Linux `owlyd` D-Bus state, active AWDL link, and peers (including
  /// any randomized Service Response TLV AirDrop port).
  static Future<OwlyStatus> owlyStatus({bool includeProbe = false}) =>
      impl.owlyStatus(includeProbe: includeProbe);
}

void _checkTarget(int scopeId, int port, int receiverFlags) {
  _checkUnsigned32(scopeId, 'scopeId');
  _checkPort(port);
  _checkUnsigned32(receiverFlags, 'receiverFlags');
}

void _checkPort(int port, {bool allowZero = false}) {
  final minimum = allowZero ? 0 : 1;
  if (port < minimum || port > 0xffff) {
    throw RangeError.range(port, minimum, 0xffff, 'port');
  }
}

void _checkUnsigned32(int value, String name) {
  if (value < 0 || value > 0xffffffff) {
    throw RangeError.range(value, 0, 0xffffffff, name);
  }
}

void _checkRange(int value, int minimum, int maximum, String name) {
  if (value < minimum || value > maximum) {
    throw RangeError.range(value, minimum, maximum, name);
  }
}

void _checkPositiveSafeInt(int value, String name) {
  // This public API is shared with Dart Web, whose exact integer range is
  // narrower than the native uint64 FFI field.
  const maxSafeInteger = 0x1fffffffffffff;
  if (value < 1 || value > maxSafeInteger) {
    throw RangeError.range(value, 1, maxSafeInteger, name);
  }
}

void _checkNoNul(String value, String name) {
  if (value.contains('\u0000')) {
    throw ArgumentError.value(value, name, 'must not contain NUL');
  }
}

bool _isUnsafeDisplayCodePoint(int rune) =>
    rune <= 0x1f ||
    (rune >= 0x7f && rune <= 0x9f) ||
    rune == 0x061c ||
    (rune >= 0x200b && rune <= 0x200f) ||
    (rune >= 0x202a && rune <= 0x202e) ||
    (rune >= 0x2060 && rune <= 0x2069) ||
    rune == 0xfeff;

void _checkPeerLabel(String value, String name, {bool allowEmpty = false}) {
  if (!allowEmpty && value.trim().isEmpty) {
    throw ArgumentError.value(value, name, 'must not be empty');
  }
  final runes = value.runes;
  if (runes.length > _maxPeerTextCharacters) {
    throw RangeError.range(
      runes.length,
      allowEmpty ? 0 : 1,
      _maxPeerTextCharacters,
      '$name.length',
    );
  }
  if (runes.any(_isUnsafeDisplayCodePoint)) {
    throw ArgumentError.value(
      value,
      name,
      'must not contain control or bidi characters',
    );
  }
}

void _checkUrls(List<String> urls) {
  if (urls.length > _maxOfferItems) {
    throw RangeError.range(urls.length, 1, _maxOfferItems, 'urls.length');
  }
  var totalBytes = 0;
  for (var i = 0; i < urls.length; i++) {
    final bytes = utf8.encode(urls[i]).length;
    if (bytes > _maxUrlBytes) {
      throw RangeError.range(bytes, 0, _maxUrlBytes, 'urls[$i].bytes');
    }
    totalBytes += bytes;
    if (totalBytes > _maxUrlOfferBytes) {
      throw RangeError.range(
        totalBytes,
        0,
        _maxUrlOfferBytes,
        'urls.totalBytes',
      );
    }
  }
}
