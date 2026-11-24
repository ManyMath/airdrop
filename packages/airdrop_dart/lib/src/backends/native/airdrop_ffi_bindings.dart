// Bindings to the airdrop_cli C ABI in native/src/{lib.rs,transfer.rs}.
//
// The build hook (hook/build.dart) compiles the crate and bundles it as a code
// asset whose ID is this library's URI, which is where @Native looks symbols
// up by default.

import 'dart:ffi';

import 'package:ffi/ffi.dart';

/// Mirrors the C struct `AirdropDevice`.
final class AirdropDeviceFfi extends Struct {
  external Pointer<Utf8> id;
  external Pointer<Utf8> name;
  @Int16()
  external int rssi;
  @Int32()
  external int isAirdrop;
  external Pointer<Uint8> manufacturerData;
  @Uint32()
  external int manufacturerDataLen;
}

/// Mirrors the C struct `AirdropDeviceList`.
final class AirdropDeviceListFfi extends Struct {
  external Pointer<AirdropDeviceFfi> devices;
  @Uint32()
  external int count;
}

// --- scanner lifecycle -------------------------------------------------------

@Native<Pointer<Void> Function()>(symbol: 'airdrop_scanner_new')
external Pointer<Void> airdropScannerNew();

@Native<Void Function(Pointer<Void>)>(symbol: 'airdrop_scanner_free')
external void airdropScannerFree(Pointer<Void> scanner);

@Native<Pointer<Utf8> Function()>(symbol: 'airdrop_last_error')
external Pointer<Utf8> airdropLastError();

// --- scanning ----------------------------------------------------------------

@Native<Int32 Function(Pointer<Void>)>(symbol: 'airdrop_start_scan')
external int airdropStartScan(Pointer<Void> scanner);

@Native<Int32 Function(Pointer<Void>)>(symbol: 'airdrop_stop_scan')
external int airdropStopScan(Pointer<Void> scanner);

/// 1 while scanning, 0 when not, -1 on a null scanner.
@Native<Int32 Function(Pointer<Void>)>(symbol: 'airdrop_is_scanning')
external int airdropIsScanning(Pointer<Void> scanner);

@Native<AirdropDeviceListFfi Function(Pointer<Void>)>(
  symbol: 'airdrop_get_devices',
)
external AirdropDeviceListFfi airdropGetDevices(Pointer<Void> scanner);

@Native<Void Function(AirdropDeviceListFfi)>(symbol: 'airdrop_device_list_free')
external void airdropDeviceListFree(AirdropDeviceListFfi list);

// --- continuity --------------------------------------------------------------

/// 1 if the Apple manufacturer data holds an AirDrop TLV (type 0x05), 0 if
/// not, -1 on a null pointer.
@Native<Int32 Function(Pointer<Uint8>, Uint32)>(
  symbol: 'airdrop_parse_continuity',
)
external int airdropParseContinuity(Pointer<Uint8> data, int len);

// --- AirDrop transfer & mDNS (owly-airdrop) ---------------------------------

@Native<Uint32 Function(Pointer<Utf8>)>(symbol: 'airdrop_interface_scope_id')
external int airdropInterfaceScopeId(Pointer<Utf8> ifname);

@Native<Pointer<Utf8> Function(Pointer<Utf8>)>(
  symbol: 'airdrop_interface_ipv6_link_local',
)
external Pointer<Utf8> airdropInterfaceIpv6LinkLocal(Pointer<Utf8> ifname);

@Native<Pointer<Utf8> Function(Uint32, Uint32)>(symbol: 'airdrop_browse_mdns')
external Pointer<Utf8> airdropBrowseMdns(int scopeId, int timeoutMs);

@Native<Pointer<Utf8> Function(Uint32)>(symbol: 'airdrop_browse_p2p')
external Pointer<Utf8> airdropBrowseP2p(int timeoutMs);

@Native<Pointer<Utf8> Function(Int32)>(symbol: 'airdrop_owly_status')
external Pointer<Utf8> airdropOwlyStatus(int includeProbe);

@Native<Pointer<Utf8> Function(Pointer<Utf8>, Uint32, Uint16)>(
  symbol: 'airdrop_discover_peer',
)
external Pointer<Utf8> airdropDiscoverPeer(
  Pointer<Utf8> addrV6,
  int scopeId,
  int port,
);

@Native<
  Pointer<Utf8> Function(
    Pointer<Utf8>,
    Uint32,
    Uint16,
    Uint32,
    Pointer<Utf8>,
    Pointer<Utf8>,
  )
>(symbol: 'airdrop_send_files')
external Pointer<Utf8> airdropSendFiles(
  Pointer<Utf8> addrV6,
  int scopeId,
  int port,
  int receiverFlags,
  Pointer<Utf8> senderName,
  Pointer<Utf8> pathsJson,
);

@Native<
  Pointer<Utf8> Function(
    Pointer<Utf8>,
    Uint32,
    Uint16,
    Pointer<Utf8>,
    Pointer<Utf8>,
  )
>(symbol: 'airdrop_send_urls')
external Pointer<Utf8> airdropSendUrls(
  Pointer<Utf8> addrV6,
  int scopeId,
  int port,
  Pointer<Utf8> senderName,
  Pointer<Utf8> urlsJson,
);

@Native<
  Pointer<Void> Function(
    Pointer<Utf8>,
    Uint32,
    Uint16,
    Uint32,
    Pointer<Utf8>,
    Pointer<Utf8>,
  )
>(symbol: 'airdrop_send_files_start')
external Pointer<Void> airdropSendFilesStart(
  Pointer<Utf8> addrV6,
  int scopeId,
  int port,
  int receiverFlags,
  Pointer<Utf8> senderName,
  Pointer<Utf8> pathsJson,
);

@Native<Pointer<Utf8> Function(Pointer<Void>)>(symbol: 'airdrop_send_poll')
external Pointer<Utf8> airdropSendPoll(Pointer<Void> handle);

@Native<Int32 Function(Pointer<Void>)>(symbol: 'airdrop_send_cancel')
external int airdropSendCancel(Pointer<Void> handle);

@Native<Void Function(Pointer<Void>)>(symbol: 'airdrop_send_free')
external void airdropSendFree(Pointer<Void> handle);

@Native<
  Pointer<Void> Function(
    Pointer<Utf8>,
    Uint32,
    Uint16,
    Pointer<Utf8>,
    Pointer<Utf8>,
    Pointer<Utf8>,
    Int32,
    Int32,
    Uint64,
    Uint32,
    Uint32,
  )
>(symbol: 'airdrop_receiver_start')
external Pointer<Void> airdropReceiverStart(
  Pointer<Utf8> bindV6,
  int scopeId,
  int port,
  Pointer<Utf8> computerName,
  Pointer<Utf8> modelName,
  Pointer<Utf8> saveDir,
  int registerMdns,
  int autoAccept,
  int maxReceiveBytes,
  int maxReceiveEntries,
  int maxConnections,
);

@Native<Uint16 Function(Pointer<Void>)>(symbol: 'airdrop_receiver_port')
external int airdropReceiverPort(Pointer<Void> handle);

@Native<Pointer<Utf8> Function(Pointer<Void>)>(
  symbol: 'airdrop_receiver_poll_events',
)
external Pointer<Utf8> airdropReceiverPollEvents(Pointer<Void> handle);

@Native<Int32 Function(Pointer<Void>, Uint64, Int32)>(
  symbol: 'airdrop_receiver_respond',
)
external int airdropReceiverRespond(
  Pointer<Void> handle,
  int requestId,
  int accept,
);

@Native<Void Function(Pointer<Void>)>(symbol: 'airdrop_receiver_stop')
external void airdropReceiverStop(Pointer<Void> handle);

@Native<
  Pointer<Uint8> Function(
    Pointer<Uint8>,
    Pointer<Uint8>,
    Uint32,
    Pointer<Uint32>,
  )
>(symbol: 'airdrop_build_ble_advert_v3')
external Pointer<Uint8> airdropBuildBleAdvertV3(
  Pointer<Uint8> tagPtr,
  Pointer<Uint8> hashesPtr,
  int hashCount,
  Pointer<Uint32> outLen,
);

@Native<Pointer<Void> Function(Pointer<Uint8>, Pointer<Uint8>, Uint32)>(
  symbol: 'airdrop_ble_advertiser_start',
)
external Pointer<Void> airdropBleAdvertiserStart(
  Pointer<Uint8> tagPtr,
  Pointer<Uint8> hashesPtr,
  int hashCount,
);

@Native<Void Function(Pointer<Void>)>(symbol: 'airdrop_ble_advertiser_stop')
external void airdropBleAdvertiserStop(Pointer<Void> handle);

@Native<Void Function(Pointer<Utf8>)>(symbol: 'airdrop_string_free')
external void airdropStringFree(Pointer<Utf8> ptr);

@Native<Void Function(Pointer<Uint8>, Uint32)>(symbol: 'airdrop_bytes_free')
external void airdropBytesFree(Pointer<Uint8> ptr, int len);

@Native<Pointer<Utf8> Function(Int32)>(symbol: 'airdrop_probe_capabilities')
external Pointer<Utf8> airdropProbeCapabilities(int deepProbe);
