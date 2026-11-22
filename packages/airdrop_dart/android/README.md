# Android host setup

The Dart build hook bundles `libairdrop_cli.so`, including `JNI_OnLoad` and an
explicit `AirdropAndroidBridge.nativeInit()` entry point. IPv6/TLS transfer only
needs the usual `INTERNET` and `ACCESS_NETWORK_STATE` permissions.

BLE scanning is not turn-key in a pure Dart package: the Android host app must
also bundle btleplug's `src/droidplug/java` helper classes and its
`io.github.gedgygedgy.rust:jni-utils:0.1.1-SNAPSHOT` Gradle dependency. Copy
`AirdropAndroidBridge.kt` into the app module, request `BLUETOOTH_SCAN` and
`BLUETOOTH_CONNECT` at runtime on API 31+, then call
`AirdropAndroidBridge.init()` before `Airdrop.startScan()` and fail visibly if
it returns `false`.
