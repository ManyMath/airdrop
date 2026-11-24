import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

import '../../exceptions.dart';
import '../../transfer.dart';
import 'airdrop_ffi_bindings.dart';

bool get isTransferSupported {
  try {
    Native.addressOf<NativeFunction<Pointer<Utf8> Function()>>(
      airdropLastError,
    );
    return true;
  } on ArgumentError {
    return false;
  }
}

String _lastError() {
  final ptr = airdropLastError();
  return ptr == nullptr ? 'unknown error' : ptr.toDartString();
}

String _takeJsonString(Pointer<Utf8> ptr, String op) {
  if (ptr == nullptr) {
    throw AirdropException('$op failed: ${_lastError()}');
  }
  try {
    return ptr.toDartString();
  } finally {
    airdropStringFree(ptr);
  }
}

List<AirdropPeer> _decodePeers(String raw) {
  final decoded = jsonDecode(raw) as List<dynamic>;
  return decoded.map((item) {
    final m = item as Map<String, dynamic>;
    return AirdropPeer(
      instance: m['instance'] as String,
      host: m['host'] as String,
      address: m['address'] as String,
      scopeId: (m['scopeId'] as num).toInt(),
      port: (m['port'] as num).toInt(),
      flags: (m['flags'] as num).toInt(),
      computerName: m['computerName'] as String?,
      modelName: m['modelName'] as String?,
      direct: m['direct'] as bool? ?? false,
    );
  }).toList();
}

AirdropSendResult _decodeSendResult(Map<String, dynamic> m) {
  final status = switch (m['status'] as String?) {
    'delivered' => AirdropSendStatus.delivered,
    'declined' => AirdropSendStatus.declined,
    'cancelled' => AirdropSendStatus.cancelled,
    _ => AirdropSendStatus.failed,
  };
  return AirdropSendResult(status: status, reason: m['reason'] as String?);
}

int interfaceScopeId(String interfaceName) {
  final cName = interfaceName.toNativeUtf8();
  try {
    return airdropInterfaceScopeId(cName);
  } finally {
    malloc.free(cName);
  }
}

String? interfaceLinkLocalIpv6(String interfaceName) {
  final cName = interfaceName.toNativeUtf8();
  try {
    final ptr = airdropInterfaceIpv6LinkLocal(cName);
    if (ptr == nullptr) return null;
    try {
      return ptr.toDartString();
    } finally {
      airdropStringFree(ptr);
    }
  } finally {
    malloc.free(cName);
  }
}

Future<List<AirdropPeer>> browseMdns({
  required int scopeId,
  required Duration timeout,
}) {
  final ms = timeout.inMilliseconds.clamp(50, 60000);
  return Isolate.run(() {
    final raw = _takeJsonString(
      airdropBrowseMdns(scopeId, ms),
      'airdrop_browse_mdns',
    );
    return _decodePeers(raw);
  });
}

Future<List<AirdropPeer>> browseP2p({required Duration timeout}) {
  final ms = timeout.inMilliseconds.clamp(50, 60000);
  return Isolate.run(() {
    final raw = _takeJsonString(airdropBrowseP2p(ms), 'airdrop_browse_p2p');
    return _decodePeers(raw);
  });
}

Future<OwlyStatus> owlyStatus({required bool includeProbe}) {
  return Isolate.run(() {
    final raw = _takeJsonString(
      airdropOwlyStatus(includeProbe ? 1 : 0),
      'airdrop_owly_status',
    );
    final m = jsonDecode(raw) as Map<String, dynamic>;
    final rawLink = m['link'] as Map<String, dynamic>?;
    final rawAnnounce = rawLink?['announce'] as Map<String, dynamic>?;
    final link = rawLink == null
        ? null
        : OwlyLink(
            interfaceName: rawLink['interface'] as String,
            index: (rawLink['index'] as num).toInt(),
            mac: rawLink['mac'] as String,
            address: rawLink['address'] as String,
            announce: rawAnnounce == null
                ? null
                : OwlyAnnounce(
                    count: (rawAnnounce['count'] as num).toInt(),
                    intervalUs: (rawAnnounce['intervalUs'] as num).toInt(),
                    pauseUs: (rawAnnounce['pauseUs'] as num).toInt(),
                  ),
          );
    final rawPeers = (m['peers'] as List<dynamic>? ?? const []);
    final peers = rawPeers.map((item) {
      final pm = item as Map<String, dynamic>;
      return OwlyPeer(
        mac: pm['mac'] as String,
        address: pm['address'] as String,
        rssi: (pm['rssi'] as num?)?.toInt(),
        port: (pm['port'] as num?)?.toInt(),
      );
    }).toList();
    return OwlyStatus(
      available: m['available'] as bool? ?? false,
      state: m['state'] as String?,
      lease: (m['lease'] as num?)?.toInt() ?? 0,
      link: link,
      peers: peers,
      probe: m['probe'] as Map<String, dynamic>?,
      error: m['error'] as String?,
    );
  });
}

Future<AirdropDiscoverInfo> discoverPeer({
  required String address,
  required int scopeId,
  required int port,
}) {
  return Isolate.run(() {
    final cAddr = address.toNativeUtf8();
    try {
      final raw = _takeJsonString(
        airdropDiscoverPeer(cAddr, scopeId, port),
        'airdrop_discover_peer',
      );
      final m = jsonDecode(raw) as Map<String, dynamic>;
      return AirdropDiscoverInfo(
        found: m['found'] as bool,
        computerName: m['computerName'] as String?,
        modelName: m['modelName'] as String?,
      );
    } finally {
      malloc.free(cAddr);
    }
  });
}

Future<AirdropSendResult> sendFiles({
  required String address,
  required int scopeId,
  required int port,
  required int receiverFlags,
  required String senderName,
  required List<String> paths,
}) {
  return Isolate.run(() {
    final cAddr = address.toNativeUtf8();
    final cSender = senderName.toNativeUtf8();
    final cPaths = jsonEncode(paths).toNativeUtf8();
    try {
      final raw = _takeJsonString(
        airdropSendFiles(cAddr, scopeId, port, receiverFlags, cSender, cPaths),
        'airdrop_send_files',
      );
      return _decodeSendResult(jsonDecode(raw) as Map<String, dynamic>);
    } finally {
      malloc.free(cAddr);
      malloc.free(cSender);
      malloc.free(cPaths);
    }
  });
}

Future<AirdropSendResult> sendUrls({
  required String address,
  required int scopeId,
  required int port,
  required String senderName,
  required List<String> urls,
}) {
  return Isolate.run(() {
    final cAddr = address.toNativeUtf8();
    final cSender = senderName.toNativeUtf8();
    final cUrls = jsonEncode(urls).toNativeUtf8();
    try {
      final raw = _takeJsonString(
        airdropSendUrls(cAddr, scopeId, port, cSender, cUrls),
        'airdrop_send_urls',
      );
      return _decodeSendResult(jsonDecode(raw) as Map<String, dynamic>);
    } finally {
      malloc.free(cAddr);
      malloc.free(cSender);
      malloc.free(cUrls);
    }
  });
}

class _FfiAirdropSendTask implements AirdropSendTask {
  _FfiAirdropSendTask(this._handle);

  Pointer<Void> _handle;
  AirdropSendProgress _last = const AirdropSendProgress(
    accepted: false,
    sentBytes: 0,
    totalBytes: 0,
    done: false,
  );

  @override
  AirdropSendProgress poll() {
    if (_handle == nullptr) return _last;
    final raw = _takeJsonString(airdropSendPoll(_handle), 'airdrop_send_poll');
    final m = jsonDecode(raw) as Map<String, dynamic>;
    final done = m['done'] as bool;
    final progress = AirdropSendProgress(
      accepted: m['accepted'] as bool,
      sentBytes: (m['sentBytes'] as num).toInt(),
      totalBytes: (m['totalBytes'] as num).toInt(),
      done: done,
      result: done ? _decodeSendResult(m) : null,
    );
    _last = progress;
    return progress;
  }

  @override
  Stream<AirdropSendProgress> progressStream({
    Duration pollInterval = const Duration(milliseconds: 50),
  }) {
    if (pollInterval <= Duration.zero) {
      throw ArgumentError.value(
        pollInterval,
        'pollInterval',
        'must be greater than zero',
      );
    }
    late final StreamController<AirdropSendProgress> controller;
    var canceled = false;
    controller = StreamController<AirdropSendProgress>(
      onListen: () async {
        try {
          while (!canceled) {
            final snap = poll();
            if (canceled) break;
            controller.add(snap);
            if (snap.done) break;
            await Future<void>.delayed(pollInterval);
          }
        } catch (error, stackTrace) {
          if (!controller.isClosed) controller.addError(error, stackTrace);
        } finally {
          await controller.close();
        }
      },
      onCancel: () {
        canceled = true;
      },
    );
    return controller.stream;
  }

  @override
  Future<AirdropSendResult> get result async {
    await for (final snap in progressStream()) {
      if (snap.done) {
        return snap.result!;
      }
    }
    return _last.result ??
        const AirdropSendResult(
          status: AirdropSendStatus.failed,
          reason: 'send handle disposed',
        );
  }

  @override
  void cancel() {
    if (_handle != nullptr) {
      airdropSendCancel(_handle);
    }
  }

  @override
  void dispose() {
    final handle = _handle;
    if (handle == nullptr) return;
    _handle = nullptr;
    airdropSendCancel(handle);
    airdropSendFree(handle);
    if (!_last.done) {
      _last = const AirdropSendProgress(
        accepted: false,
        sentBytes: 0,
        totalBytes: 0,
        done: true,
        result: AirdropSendResult(
          status: AirdropSendStatus.cancelled,
          reason: 'send handle disposed',
        ),
      );
    }
  }
}

Future<AirdropSendTask> startSendFiles({
  required String address,
  required int scopeId,
  required int port,
  required int receiverFlags,
  required String senderName,
  required List<String> paths,
}) async {
  final addr = await Isolate.run(() {
    final cAddr = address.toNativeUtf8();
    final cSender = senderName.toNativeUtf8();
    final cPaths = jsonEncode(paths).toNativeUtf8();
    try {
      final handle = airdropSendFilesStart(
        cAddr,
        scopeId,
        port,
        receiverFlags,
        cSender,
        cPaths,
      );
      if (handle == nullptr) {
        throw AirdropException(
          'airdrop_send_files_start failed: ${_lastError()}',
        );
      }
      return handle.address;
    } finally {
      malloc.free(cAddr);
      malloc.free(cSender);
      malloc.free(cPaths);
    }
  });
  return _FfiAirdropSendTask(Pointer<Void>.fromAddress(addr));
}

T _withNativeTagAndHashes<T>(
  Uint8List tag,
  List<Uint8List> hashes,
  T Function(Pointer<Uint8> cTag, Pointer<Uint8> cHashes, int count) callback,
) {
  if (tag.length != 3) {
    throw ArgumentError.value(tag.length, 'tag', 'must be 3 bytes');
  }
  final cTag = malloc<Uint8>(3);
  final count = hashes.length.clamp(0, 4);
  final cHashes = count == 0 ? nullptr : malloc<Uint8>(count * 2);
  try {
    cTag.asTypedList(3).setAll(0, tag);
    if (count > 0) {
      final flat = cHashes.asTypedList(count * 2);
      for (var i = 0; i < count; i++) {
        if (hashes[i].length != 2) {
          throw ArgumentError.value(
            hashes[i].length,
            'hashes[$i]',
            'each contact hash must be 2 bytes',
          );
        }
        flat[i * 2] = hashes[i][0];
        flat[i * 2 + 1] = hashes[i][1];
      }
    }
    return callback(cTag, cHashes, count);
  } finally {
    malloc.free(cTag);
    if (cHashes != nullptr) malloc.free(cHashes);
  }
}

Uint8List buildBleAdvertV3({
  required Uint8List tag,
  required List<Uint8List> hashes,
}) {
  return _withNativeTagAndHashes(tag, hashes, (cTag, cHashes, count) {
    final outLen = malloc<Uint32>(1);
    try {
      final ptr = airdropBuildBleAdvertV3(cTag, cHashes, count, outLen);
      if (ptr == nullptr) {
        throw AirdropException(
          'airdrop_build_ble_advert_v3 failed: ${_lastError()}',
        );
      }
      final len = outLen.value;
      try {
        return Uint8List.fromList(ptr.asTypedList(len));
      } finally {
        airdropBytesFree(ptr, len);
      }
    } finally {
      malloc.free(outLen);
    }
  });
}

class _FfiBleAdvertiser implements AirdropBleAdvertiser {
  _FfiBleAdvertiser(this._handle);

  Pointer<Void> _handle;

  @override
  Future<void> stop() async {
    final handle = _handle;
    if (handle == nullptr) return;
    _handle = nullptr;
    await Isolate.run(() => airdropBleAdvertiserStop(handle));
  }
}

Future<AirdropBleAdvertiser> startBleWakeAdvert({
  required Uint8List tag,
  required List<Uint8List> hashes,
}) async {
  // Validate synchronously up front before spawning the background isolate.
  final tagCopy = Uint8List.fromList(tag);
  final hashesCopy = hashes.map((h) => Uint8List.fromList(h)).toList();
  final addr = await Isolate.run(() {
    return _withNativeTagAndHashes(tagCopy, hashesCopy, (cTag, cHashes, count) {
      final handle = airdropBleAdvertiserStart(cTag, cHashes, count);
      if (handle == nullptr) {
        throw AirdropException(
          'airdrop_ble_advertiser_start failed: ${_lastError()}',
        );
      }
      return handle.address;
    });
  });
  return _FfiBleAdvertiser(Pointer<Void>.fromAddress(addr));
}

class _FfiAirdropReceiver implements AirdropReceiver {
  _FfiAirdropReceiver(this._handle, this.port);

  Pointer<Void> _handle;
  @override
  final int port;
  bool _stopped = false;

  @override
  List<AirdropReceiveEvent> pollEvents() {
    if (_handle == nullptr) return const [];
    final raw = _takeJsonString(
      airdropReceiverPollEvents(_handle),
      'airdrop_receiver_poll_events',
    );
    final list = jsonDecode(raw) as List<dynamic>;
    return list.map((item) {
      final m = item as Map<String, dynamic>;
      final rawFiles = m['files'] as List<dynamic>?;
      final files = rawFiles == null
          ? const <AirdropAskFile>[]
          : rawFiles.map((f) {
              final fm = f as Map<String, dynamic>;
              return AirdropAskFile(
                name: fm['name'] as String,
                fileType: fm['fileType'] as String,
                size: (fm['size'] as num?)?.toInt(),
                isDirectory: fm['isDirectory'] as bool,
              );
            }).toList();
      return AirdropReceiveEvent(
        kind: m['kind'] as String,
        id: (m['id'] as num?)?.toInt(),
        peer: m['peer'] as String?,
        senderName: m['senderName'] as String?,
        senderModel: m['senderModel'] as String?,
        files: files,
        paths: (m['paths'] as List<dynamic>?)?.cast<String>() ?? const [],
        urls: (m['urls'] as List<dynamic>?)?.cast<String>() ?? const [],
        reason: m['reason'] as String?,
      );
    }).toList();
  }

  @override
  Stream<AirdropReceiveEvent> eventsStream({
    Duration pollInterval = const Duration(milliseconds: 50),
  }) {
    if (pollInterval <= Duration.zero) {
      throw ArgumentError.value(
        pollInterval,
        'pollInterval',
        'must be greater than zero',
      );
    }
    late final StreamController<AirdropReceiveEvent> controller;
    var canceled = false;
    controller = StreamController<AirdropReceiveEvent>(
      onListen: () async {
        try {
          while (!canceled && !_stopped && _handle != nullptr) {
            for (final ev in pollEvents()) {
              if (canceled) break;
              controller.add(ev);
            }
            if (canceled || _stopped) break;
            await Future<void>.delayed(pollInterval);
          }
        } catch (error, stackTrace) {
          if (!controller.isClosed) controller.addError(error, stackTrace);
        } finally {
          await controller.close();
        }
      },
      onCancel: () {
        canceled = true;
      },
    );
    return controller.stream;
  }

  @override
  bool accept(int requestId) {
    if (_handle == nullptr || requestId < 0) return false;
    return airdropReceiverRespond(_handle, requestId, 1) == 0;
  }

  @override
  bool decline(int requestId) {
    if (_handle == nullptr || requestId < 0) return false;
    return airdropReceiverRespond(_handle, requestId, 0) == 0;
  }

  @override
  Future<void> stop() async {
    _stopped = true;
    final handle = _handle;
    if (handle == nullptr) return;
    _handle = nullptr;
    await Isolate.run(() => airdropReceiverStop(handle));
  }
}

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
}) async {
  final (ptr, actualPort) = await Isolate.run(() {
    final cBind = bindAddress.toNativeUtf8();
    final cComp = computerName.toNativeUtf8();
    final cModel = modelName.toNativeUtf8();
    final cSave = saveDir.toNativeUtf8();
    try {
      final handle = airdropReceiverStart(
        cBind,
        scopeId,
        port,
        cComp,
        cModel,
        cSave,
        registerMdns ? 1 : 0,
        autoAccept ? 1 : 0,
        maxReceiveBytes,
        maxReceiveEntries,
        maxConnections,
      );
      if (handle == nullptr) {
        throw AirdropException(
          'airdrop_receiver_start failed: ${_lastError()}',
        );
      }
      final boundPort = airdropReceiverPort(handle);
      return (handle.address, boundPort);
    } finally {
      malloc.free(cBind);
      malloc.free(cComp);
      malloc.free(cModel);
      malloc.free(cSave);
    }
  });
  return _FfiAirdropReceiver(Pointer<Void>.fromAddress(ptr), actualPort);
}
