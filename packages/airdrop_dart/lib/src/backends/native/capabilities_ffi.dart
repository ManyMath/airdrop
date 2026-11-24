import 'dart:convert';
import 'dart:ffi';
import 'dart:isolate';

import 'package:ffi/ffi.dart';

import '../../capabilities.dart';
import '../../exceptions.dart';
import 'airdrop_ffi_bindings.dart';

AirdropCapabilityStage _parseStage(String raw) => switch (raw) {
  'bleDiscovery' => AirdropCapabilityStage.bleDiscovery,
  'bleWake' => AirdropCapabilityStage.bleWake,
  'awdlFrameObservation' => AirdropCapabilityStage.awdlFrameObservation,
  'awdlParticipation' => AirdropCapabilityStage.awdlParticipation,
  'bonjourDiscovery' => AirdropCapabilityStage.bonjourDiscovery,
  'protocolDiscovery' => AirdropCapabilityStage.protocolDiscovery,
  'send' => AirdropCapabilityStage.send,
  'receive' => AirdropCapabilityStage.receive,
  'consentAndDecline' => AirdropCapabilityStage.consentAndDecline,
  'cancellation' => AirdropCapabilityStage.cancellation,
  'payloadIntegrity' => AirdropCapabilityStage.payloadIntegrity,
  _ => throw FormatException('Unknown capability stage: $raw'),
};

AirdropCapabilityAvailability _parseAvailability(String raw) => switch (raw) {
  'available' => AirdropCapabilityAvailability.available,
  'degraded' => AirdropCapabilityAvailability.degraded,
  'requiresConfiguration' =>
    AirdropCapabilityAvailability.requiresConfiguration,
  'requiresExternalHardware' =>
    AirdropCapabilityAvailability.requiresExternalHardware,
  'blockedByOsApi' => AirdropCapabilityAvailability.blockedByOsApi,
  _ => AirdropCapabilityAvailability.unsupported,
};

Future<AirdropCapabilityReport> probeCapabilities({required bool deepProbe}) {
  return Isolate.run(() {
    final ptr = airdropProbeCapabilities(deepProbe ? 1 : 0);
    if (ptr == nullptr) {
      final err = airdropLastError();
      final msg = err == nullptr ? 'unknown error' : err.toDartString();
      throw AirdropException('airdrop_probe_capabilities failed: $msg');
    }
    final raw = () {
      try {
        return ptr.toDartString();
      } finally {
        airdropStringFree(ptr);
      }
    }();
    final map = jsonDecode(raw) as Map<String, dynamic>;
    final dongles = (map['usbDongles'] as List<dynamic>? ?? const []).map((d) {
      final dm = d as Map<String, dynamic>;
      return AirdropUsbDongleInfo(
        vidPid: dm['vidPid'] as String,
        chipset: dm['chipset'] as String,
        supports5GhzAwdl: dm['supports5GhzAwdl'] as bool,
        driverReady: dm['driverReady'] as bool,
        detail: dm['detail'] as String,
      );
    }).toList();
    final layers = (map['layers'] as List<dynamic>).map((item) {
      final lm = item as Map<String, dynamic>;
      return AirdropLayerCapability(
        stage: _parseStage(lm['stage'] as String),
        availability: _parseAvailability(lm['availability'] as String),
        mechanism: lm['mechanism'] as String,
        reason: lm['reason'] as String,
        nextExperiment: lm['nextExperiment'] as String,
      );
    }).toList();
    final details = <String, String>{
      for (final e
          in (map['details'] as Map<String, dynamic>? ?? const {}).entries)
        e.key: e.value.toString(),
    };
    return AirdropCapabilityReport(
      platform: map['platform'] as String,
      architecture: map['architecture'] as String,
      usbDongles: dongles,
      layers: layers,
      details: details,
    );
  });
}
