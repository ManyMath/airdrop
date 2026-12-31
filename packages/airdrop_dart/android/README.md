# Android host setup

The Dart build hook bundles `libairdrop_cli.so`, including `JNI_OnLoad` and
explicit JNI entry points on `AirdropAndroidBridge`. IPv6/TLS transfer only
needs the usual `INTERNET` and `ACCESS_NETWORK_STATE` permissions.

BLE access and USB OTG radio discovery require host Android integration. The
Android host app must:

1. Copy [`AirdropAndroidBridge.kt`](AirdropAndroidBridge.kt) into the app module
   without changing its `com.manymath.airdrop` package. For BLE wake
   advertising, either depend on `bluetooth_flutter` (which bundles
   `com.manymath.bluetooth_flutter.BleAdvertiser` and its consumer ProGuard
   rules) or also copy [`BleAdvertiser.java`](BleAdvertiser.java) into the app
   module without changing its `com.manymath.bluetooth_flutter` package. No
   external `droidplug` Java sources or snapshot Maven repositories are
   required: the bridge drives Android's framework `BluetoothLeScanner`
   (including BLE 5 extended adverts on API 26+) and delegates BLE advertising
   through `bluetooth_core::advertise` to `BleAdvertiser`. (`init()` also probes
   optional btleplug helpers as a fallback if present.)

   `libairdrop_cli.so` calls the scan, USB-fd, `take*Error`, and `BleAdvertiser`
   methods by name over JNI. Because some have no Kotlin/Java callers, protect
   them from R8/ProGuard removal in release builds by adding these rules to the
   app's `proguard-rules.pro` (the `BleAdvertiser` rule is already shipped in
   `bluetooth_flutter`'s `consumer-rules.pro` when using that plugin):

   ```proguard
   -keep class com.manymath.airdrop.AirdropAndroidBridge {
       public static <methods>;
       native <methods>;
   }
   -keep class com.manymath.bluetooth_flutter.BleAdvertiser {
       public static <methods>;
   }
   ```

2. Declare the appropriate Bluetooth (and optional USB host) features and
   permissions in `AndroidManifest.xml`:

   ```xml
   <uses-feature android:name="android.hardware.usb.host" android:required="false" />
   <uses-permission android:name="android.permission.INTERNET" />
   <uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />
   <uses-permission android:name="android.permission.BLUETOOTH"
       android:maxSdkVersion="30" />
   <uses-permission android:name="android.permission.BLUETOOTH_ADMIN"
       android:maxSdkVersion="30" />
   <uses-permission android:name="android.permission.ACCESS_FINE_LOCATION"
       android:maxSdkVersion="30" />
   <uses-permission android:name="android.permission.BLUETOOTH_SCAN"
       android:usesPermissionFlags="neverForLocation" />
   <uses-permission android:name="android.permission.BLUETOOTH_CONNECT" />
   <uses-permission android:name="android.permission.BLUETOOTH_ADVERTISE" />

   <queries>
       <package android:name="com.google.android.gms" />
   </queries>
   ```

3. Request `BLUETOOTH_SCAN`, `BLUETOOTH_CONNECT`, and `BLUETOOTH_ADVERTISE` at
   runtime on API 31+ (or `ACCESS_FINE_LOCATION` on API <= 30) before scanning
   or advertising.
4. Call `AirdropAndroidBridge.init(applicationContext)` on startup (or
   `AirdropAndroidBridge.initScanner(applicationContext)` when you want a single
   boolean confirming both bridge init and BLE scan readiness). You can also
   inspect `isInitialized()`, `isScannerInitialized()`, `isBleScanSupported(context)`,
   `isBleWakeSupported(context)`, `isWifiAwareSupported(context)`, and
   `probePlatformStateJson()`.

## BLE Continuity & AirDrop v3 Wake

- `Airdrop.startScan()` / `Airdrop.getDevices()` captures nearby Apple `0x004C`
  Continuity TLVs (`0x02`, `0x05`, `0x07`, `0x0F`, `0x10`) and Android-emitted
  AirDrop v3 beacons using framework `BluetoothLeScanner` in low-latency mode.
- `AirdropTransfer.startBleWakeAdvert()` emits the 20-byte AirDrop v3
  manufacturer payload (`0x004C`, `0x05`) using connectable, low-latency legacy
  advertising when the adapter reports LE multiple-advertisement support.
  Calling `AirdropBleAdvertiser.stop()` stops the advertisement safely.

## Quick Share, Wi-Fi Aware & External USB OTG Radio Support

Google Play Services Quick Share (`com.google.android.gms`) is present on
standard Play-certified Android handsets, including MediaTek Dimensity / Helio
devices, for Android/Quick Share transfers over BLE + Wi-Fi Direct/Hotspot.
However:

- **No public Android AWDL API exists**, and Apple AWDL interoperability inside
  Quick Share is restricted to privileged system firmware/Wi-Fi Aware on
  supported Pixel hardware. Devices without `android.hardware.wifi.aware` (for
  example MediaTek `MT6878` Solana Seeker and `MT6789` Blackview Active 5)
  cannot expose Apple AWDL frames from the internal Wi-Fi chipset.
- `AirdropAndroidBridge` therefore exposes Android's standard `UsbManager`
  permission and file-descriptor handoff (`hasUsbPermission`,
  `requestUsbPermission`, `openUsbDeviceFd`, `closeUsbDeviceFd`) so an external
  MT7612U (`0e8d:7612`, via `owly-userspace` `UsbRadioHandle::open_from_fd`) can
  supply userspace AWDL transport when attached via USB OTG.
- The `AirdropTransfer` / `AirdropReceiver` HTTPS + CPIO/bplist/TLS state machine
  supports `aarch64-linux-android` over any mutually reachable IPv6 transport,
  including an active OTG AWDL interface.
