@TestOn('vm')
library;

import 'package:airdrop/airdrop.dart';
import 'package:test/test.dart';

void main() {
  test(
    'AirdropCapabilities.probe reports all 11 protocol stages cleanly',
    () async {
      final report = await AirdropCapabilities.probe(deepProbe: true);
      expect(report.platform, isNotEmpty);
      expect(report.architecture, isNotEmpty);
      expect(report.layers.length, AirdropCapabilityStage.values.length);

      for (final stage in AirdropCapabilityStage.values) {
        final entry = report[stage];
        expect(entry.stage, stage);
        expect(entry.mechanism, isNotEmpty);
        expect(entry.reason, isNotEmpty);
        expect(entry.nextExperiment, isNotEmpty);
      }
    },
  );
}
