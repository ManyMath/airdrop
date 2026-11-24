# Android host setup

The Dart build hook bundles `libairdrop_cli.so`, including `JNI_OnLoad` and an
explicit `AirdropAndroidBridge.nativeInit()` entry point. IPv6/TLS transfer only
needs the usual `INTERNET` and `ACCESS_NETWORK_STATE` permissions.

BLE access is not turn-key in a pure Dart package. The Android host app must:

1. For scanning, bundle btleplug's `src/droidplug/java` helper classes and its
   `io.github.gedgygedgy.rust:jni-utils:0.1.1-SNAPSHOT` Gradle dependency.
2. Copy [`AirdropAndroidBridge.kt`](AirdropAndroidBridge.kt) into the app module
   without changing its `com.manymath.airdrop` package.
3. Declare the appropriate Bluetooth permissions in `AndroidManifest.xml`:

   ```xml
   <uses-permission android:name="android.permission.BLUETOOTH"
       android:maxSdkVersion="30" />
   <uses-permission android:name="android.permission.BLUETOOTH_ADMIN"
       android:maxSdkVersion="30" />
   <uses-permission android:name="android.permission.BLUETOOTH_SCAN"
       android:usesPermissionFlags="neverForLocation" />
   <uses-permission android:name="android.permission.BLUETOOTH_CONNECT" />
   <uses-permission android:name="android.permission.BLUETOOTH_ADVERTISE" />
   ```

4. Request `BLUETOOTH_SCAN`, `BLUETOOTH_CONNECT`, and
   `BLUETOOTH_ADVERTISE` at runtime on API 31 or newer before using the related
   operations. Pre-31 scanning may also require location permission according
   to the host app's target SDK and scanning behavior.
5. Before scanning, call
   `AirdropAndroidBridge.initScanner(applicationContext)` and fail visibly if
   it returns `false`. Before advertising only, call
   `AirdropAndroidBridge.init(applicationContext)` instead. `init` attempts the
   scanner setup for compatibility but reports core bridge readiness, so the
   stricter `initScanner` result is the one scanner hosts should check. You can
   also inspect `isInitialized()`, `isScannerInitialized()`, and
   `isBleWakeSupported(context)` at runtime before calling FFI operations.

`startBleWakeAdvert` requires an enabled Bluetooth adapter that reports LE
multiple-advertisement support. It emits the package's existing 20-byte AirDrop
v3 manufacturer payload under Apple's company identifier (`0x004c`) using
connectable, low-latency legacy advertising. Start failures (missing permission,
disabled or unsupported adapter, exhausted advertiser slots, oversized data,
or timeout) are returned through the normal Dart exception path. Calling
`AirdropBleAdvertiser.stop()` removes the active advertisement; repeated stops
are harmless.

This Android support is only the BLE discovery/wake signal. Android's public
APIs do not supply Apple's AWDL link, so the bridge alone does not make Android
appear as a complete AirDrop receiver or enable a transfer to an iPhone. A
successful device test proves that the Apple manufacturer advertisement is on
the air; transfer interoperability still requires a mutually reachable IP
transport and the AirDrop Bonjour/HTTPS exchange.
