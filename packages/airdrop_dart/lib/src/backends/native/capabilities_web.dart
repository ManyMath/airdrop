import '../../capabilities.dart';
import '../web/web_ble_backend.dart';

Future<AirdropCapabilityReport> probeCapabilities({
  required bool deepProbe,
}) async {
  final webBle = WebBleBackend();
  final bleAvailable = webBle.isAvailable;

  AirdropLayerCapability blocked(AirdropCapabilityStage stage, String reason) =>
      AirdropLayerCapability(
        stage: stage,
        availability: AirdropCapabilityAvailability.blockedByOsApi,
        mechanism: 'Browser sandbox',
        reason: reason,
        nextExperiment:
            'Use native desktop/mobile target for AWDL/HTTPS AirDrop',
      );

  return AirdropCapabilityReport(
    platform: 'web',
    architecture: 'js_wasm',
    usbDongles: const [],
    layers: [
      AirdropLayerCapability(
        stage: AirdropCapabilityStage.bleDiscovery,
        availability: bleAvailable
            ? AirdropCapabilityAvailability.degraded
            : AirdropCapabilityAvailability.requiresConfiguration,
        mechanism: 'Web Bluetooth navigator.bluetooth.requestLEScan()',
        reason: bleAvailable
            ? 'Experimental passive scan API present; Chromium blocks 0x004C GATT access'
            : 'Requires Chrome with #enable-experimental-web-platform-features on HTTPS/localhost',
        nextExperiment:
            'Passively observe 0x004C 0x05 Continuity manufacturer data on desktop Chrome',
      ),
      blocked(
        AirdropCapabilityStage.bleWake,
        'Web Bluetooth provides no raw BLE peripheral manufacturer-data advertising API',
      ),
      blocked(
        AirdropCapabilityStage.awdlFrameObservation,
        'Browsers cannot access 802.11 monitor/injection sockets or WebUSB raw radios safely for AWDL',
      ),
      blocked(
        AirdropCapabilityStage.awdlParticipation,
        'Browsers cannot create awdl0 network interfaces or join AWDL peer schedules',
      ),
      blocked(
        AirdropCapabilityStage.bonjourDiscovery,
        'Browsers do not expose raw multicast UDP 5353 ff02::fb sockets for _airdrop._tcp',
      ),
      blocked(
        AirdropCapabilityStage.protocolDiscovery,
        'Browsers block link-local self-signed mutual/anonymous TLS AirDrop endpoints',
      ),
      blocked(
        AirdropCapabilityStage.send,
        'Requires AWDL IPv6 link + AirDrop TLS',
      ),
      blocked(
        AirdropCapabilityStage.receive,
        'Browsers cannot host TCP TLS listeners',
      ),
      blocked(
        AirdropCapabilityStage.consentAndDecline,
        'Requires AirDrop HTTPS receiver',
      ),
      blocked(
        AirdropCapabilityStage.cancellation,
        'Requires AirDrop HTTPS transfer session',
      ),
      blocked(
        AirdropCapabilityStage.payloadIntegrity,
        'Requires AirDrop CPIO receiver extraction',
      ),
    ],
    details: {'webBleAvailable': bleAvailable.toString()},
  );
}
