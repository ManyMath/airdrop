import 'backends/native/capabilities_ffi.dart'
    if (dart.library.js_interop) 'backends/native/capabilities_web.dart'
    as impl;

/// Individual protocol and transport layers for authentic AirDrop interoperability.
enum AirdropCapabilityStage {
  bleDiscovery,
  bleWake,
  awdlFrameObservation,
  awdlParticipation,
  bonjourDiscovery,
  protocolDiscovery,
  send,
  receive,
  consentAndDecline,
  cancellation,
  payloadIntegrity,
}

/// Availability classification for one AirDrop capability stage.
enum AirdropCapabilityAvailability {
  available,
  degraded,
  requiresConfiguration,
  requiresExternalHardware,
  blockedByOsApi,
  unsupported,
}

/// Detected USB Wi-Fi dongle relevant to userspace AWDL (`MT7612U` vs `AR9271`).
class AirdropUsbDongleInfo {
  const AirdropUsbDongleInfo({
    required this.vidPid,
    required this.chipset,
    required this.supports5GhzAwdl,
    required this.driverReady,
    required this.detail,
  });

  final String vidPid;
  final String chipset;
  final bool supports5GhzAwdl;
  final bool driverReady;
  final String detail;
}

/// Detailed capability result for a single [AirdropCapabilityStage].
class AirdropLayerCapability {
  const AirdropLayerCapability({
    required this.stage,
    required this.availability,
    required this.mechanism,
    required this.reason,
    required this.nextExperiment,
  });

  final AirdropCapabilityStage stage;
  final AirdropCapabilityAvailability availability;
  final String mechanism;
  final String reason;
  final String nextExperiment;
}

/// Layered platform/hardware capability report.
///
/// Deliberately exposes per-stage capability entries rather than collapsing
/// discovery, BLE wake, AWDL link participation, and HTTP transfer into a single
/// misleading boolean.
class AirdropCapabilityReport {
  AirdropCapabilityReport({
    required this.platform,
    required this.architecture,
    required List<AirdropUsbDongleInfo> usbDongles,
    required List<AirdropLayerCapability> layers,
    required Map<String, String> details,
  }) : usbDongles = List.unmodifiable(usbDongles),
       layers = List.unmodifiable(layers),
       details = Map.unmodifiable(details),
       _byStage = Map.unmodifiable({
         for (final item in layers) item.stage: item,
       });

  final String platform;
  final String architecture;
  final List<AirdropUsbDongleInfo> usbDongles;
  final List<AirdropLayerCapability> layers;
  final Map<String, String> details;
  final Map<AirdropCapabilityStage, AirdropLayerCapability> _byStage;

  AirdropLayerCapability? layer(AirdropCapabilityStage stage) =>
      _byStage[stage];

  AirdropLayerCapability operator [](AirdropCapabilityStage stage) {
    final entry = _byStage[stage];
    if (entry == null) {
      throw StateError('Missing capability entry for ${stage.name}');
    }
    return entry;
  }
}

/// Programmatic probe for layered AirDrop capabilities on the current runtime.
class AirdropCapabilities {
  AirdropCapabilities._();

  static Future<AirdropCapabilityReport> probe({bool deepProbe = false}) =>
      impl.probeCapabilities(deepProbe: deepProbe);
}
