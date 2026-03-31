/// Flutter integration for the `airdrop_dart` package.
///
/// This package contributes the native `airdrop_cli` library to your Flutter
/// app (built automatically via cargokit) and re-exports the full
/// `airdrop_dart` API.
library;

import 'package:airdrop_dart/airdrop_dart.dart';

export 'package:airdrop_dart/airdrop_dart.dart';

abstract final class AirdropFlutter {
  static Future<String> ensureInitialized() async {
    final backend = Airdrop.backend;
    if (backend.isAvailable) {
      await backend.initialize();
    }
    return backend.name;
  }
}
