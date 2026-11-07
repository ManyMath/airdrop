// Bindings to the airdrop_cli C ABI in native/src/lib.rs.
//
// The build hook (hook/build.dart) compiles the crate and bundles it as a code
// asset whose ID is this library's URI, which is where @Native looks symbols
// up by default. The scanner handle is opaque and owned by the native side.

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
/// not, -1 on a null pointer. Needs no adapter, so it doubles as the
/// "did the hook build and bundle the library" check in the tests.
@Native<Int32 Function(Pointer<Uint8>, Uint32)>(
  symbol: 'airdrop_parse_continuity',
)
external int airdropParseContinuity(Pointer<Uint8> data, int len);
