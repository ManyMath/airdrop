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

int interfaceScopeId(String interfaceName) {
  final cName = interfaceName.toNativeUtf8();
  try {
    return airdropInterfaceScopeId(cName);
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
      );
    }).toList();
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
      final m = jsonDecode(raw) as Map<String, dynamic>;
      final status = switch (m['status'] as String) {
        'delivered' => AirdropSendStatus.delivered,
        'declined' => AirdropSendStatus.declined,
        _ => AirdropSendStatus.failed,
      };
      return AirdropSendResult(status: status, reason: m['reason'] as String?);
    } finally {
      malloc.free(cAddr);
      malloc.free(cSender);
      malloc.free(cPaths);
    }
  });
}

Uint8List buildBleAdvertV3({
  required Uint8List tag,
  required List<Uint8List> hashes,
}) {
  if (tag.length != 3) {
    throw ArgumentError.value(tag.length, 'tag', 'must be 3 bytes');
  }
  final cTag = malloc<Uint8>(3);
  final count = hashes.length.clamp(0, 4);
  final cHashes = count == 0 ? nullptr : malloc<Uint8>(count * 2);
  final outLen = malloc<Uint32>(1);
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
    malloc.free(cTag);
    if (cHashes != nullptr) malloc.free(cHashes);
    malloc.free(outLen);
  }
}

class _FfiAirdropReceiver implements AirdropReceiver {
  _FfiAirdropReceiver(this._handle, this.port);

  Pointer<Void> _handle;
  @override
  final int port;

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
      return AirdropReceiveEvent(
        kind: m['kind'] as String,
        id: (m['id'] as num?)?.toInt(),
        peer: m['peer'] as String?,
        senderName: m['senderName'] as String?,
        paths: (m['paths'] as List<dynamic>?)?.cast<String>() ?? const [],
        urls: (m['urls'] as List<dynamic>?)?.cast<String>() ?? const [],
        reason: m['reason'] as String?,
      );
    }).toList();
  }

  @override
  Future<void> stop() async {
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
