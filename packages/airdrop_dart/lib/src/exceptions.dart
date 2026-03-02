class AirdropException implements Exception {
  const AirdropException(this.message);

  final String message;

  @override
  String toString() => 'AirdropException: $message';
}

class NoBackendAvailableException extends AirdropException {
  const NoBackendAvailableException([
    super.message =
        'No airdrop backend is available in this environment. '
        'Register one with Airdrop.registerBackend, or use airdrop_flutter.',
  ]);
}

class ScanException extends AirdropException {
  const ScanException(super.message);
}
