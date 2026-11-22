import '../../airdrop_backend.dart';
import '../web/web_ble_backend.dart';

AirdropBackend? createNativeBackend() => WebBleBackend();
