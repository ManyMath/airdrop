package com.manymath.airdrop

import android.Manifest
import android.app.PendingIntent
import android.bluetooth.BluetoothManager
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.bluetooth.le.BluetoothLeScanner
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.provider.Settings
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

/**
 * Provides zero-dependency Android BLE scanning (`BluetoothLeScanner`), Apple
 * AirDrop v3 BLE wake advertising (`BluetoothLeAdvertiser`), USB OTG radio
 * descriptor handoff (`UsbManager`), and runtime capability state reporting
 * over JNI for `libairdrop_cli.so`.
 *
 * Copy this file into the host app module without changing its
 * `com.manymath.airdrop` package, and call [init] or [initScanner] with the
 * application context at startup.
 */
object AirdropAndroidBridge {
    private const val APPLE_COMPANY_ID = 0x004c
    private const val AIRDROP_V3_PAYLOAD_BYTES = 20
    private const val START_TIMEOUT_SECONDS = 5L
    private const val SCAN_VERIFY_MILLIS = 150L
    private const val USB_PERMISSION_TIMEOUT_SECONDS = 30L
    private const val ACTION_USB_PERMISSION = "com.manymath.airdrop.USB_PERMISSION"
    private const val GMS_PACKAGE = "com.google.android.gms"

    @Volatile
    private var loaded: Boolean = false

    @Volatile
    private var applicationContext: Context? = null

    @Volatile
    private var btleplugScannerInitialized: Boolean = false

    private val nextAdvertiserId = AtomicLong(1)
    private val advertisers = ConcurrentHashMap<Long, ActiveAdvertiser>()
    private val lastAdvertiserError = ThreadLocal<String>()

    private val nextScannerId = AtomicLong(1)
    private val scanners = ConcurrentHashMap<Long, ActiveScanner>()
    private val lastScanError = ThreadLocal<String>()

    private val openUsbConnections = ConcurrentHashMap<Int, UsbDeviceConnection>()
    private val lastUsbError = ThreadLocal<String>()

    private data class ActiveAdvertiser(
        val advertiser: android.bluetooth.le.BluetoothLeAdvertiser,
        val callback: AdvertiseCallback,
    )

    private data class ActiveScanner(
        val scanner: BluetoothLeScanner,
        val callback: ScanCallback,
    )

    @JvmStatic
    external fun nativeInit(): Boolean

    @JvmStatic
    external fun nativeInitScanner(): Boolean

    @JvmStatic
    private external fun nativeOnBleScanResult(
        id: String,
        name: String?,
        rssi: Int,
        appleData: ByteArray?,
    )

    @JvmStatic
    private external fun nativeSetPlatformState(json: String)

    @JvmStatic
    @Synchronized
    fun init(context: Context): Boolean {
        applicationContext = context.applicationContext
        if (!loaded) {
            System.loadLibrary("airdrop_cli")
            loaded = true
        }
        if (!nativeInit()) return false

        // Keep optional btleplug/droidplug initialization best-effort so hosts
        // can scan via framework BluetoothLeScanner without extra Java deps.
        btleplugScannerInitialized = nativeInitScanner()
        refreshPlatformState()
        return true
    }

    /**
     * Initializes the bridge and verifies BLE scan readiness (native Android
     * [BluetoothLeScanner] or optional btleplug/droidplug fallback).
     */
    @JvmStatic
    @Synchronized
    fun initScanner(context: Context): Boolean {
        if (!init(context)) return false
        return isBleScanSupported(context) || btleplugScannerInitialized
    }

    /** Reports whether [init] succeeded and an application context is retained. */
    @JvmStatic
    fun isInitialized(): Boolean = loaded && applicationContext != null

    /**
     * Reports whether BLE Continuity scanning is ready using Android's
     * framework [BluetoothLeScanner] or optional btleplug helpers.
     */
    @JvmStatic
    fun isScannerInitialized(): Boolean {
        val context = applicationContext ?: return btleplugScannerInitialized
        return (loaded && isBleScanSupported(context)) || btleplugScannerInitialized
    }

    /** Reports whether the optional btleplug/droidplug helpers initialized. */
    @JvmStatic
    fun isBtleplugScannerInitialized(): Boolean = btleplugScannerInitialized

    /** Reports whether Bluetooth is enabled and supports LE scanning. */
    @JvmStatic
    fun isBleScanSupported(context: Context): Boolean {
        if (!hasBleScanPermission(context)) return false
        val manager = context.getSystemService(BluetoothManager::class.java) ?: return false
        val adapter = manager.adapter ?: return false
        return adapter.isEnabled && adapter.bluetoothLeScanner != null
    }

    /** Reports whether Bluetooth is enabled and supports LE peripheral advertising. */
    @JvmStatic
    fun isBleWakeSupported(context: Context): Boolean {
        if (!hasBleAdvertisePermission(context)) return false
        val manager = context.getSystemService(BluetoothManager::class.java) ?: return false
        val adapter = manager.adapter ?: return false
        return adapter.isEnabled && adapter.isMultipleAdvertisementSupported
    }

    /** Reports whether Android Wi-Fi Aware (`PackageManager.FEATURE_WIFI_AWARE`) is present. */
    @JvmStatic
    fun isWifiAwareSupported(context: Context): Boolean =
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            context.packageManager.hasSystemFeature(PackageManager.FEATURE_WIFI_AWARE)

    /** Refreshes the runtime platform/radio capability snapshot into native Rust state. */
    @JvmStatic
    fun refreshPlatformState(): String {
        val json = probePlatformStateJson()
        if (loaded) {
            try {
                nativeSetPlatformState(json)
            } catch (_: UnsatisfiedLinkError) {
                // Capability probing module may be absent in standalone builds.
            }
        }
        return json
    }

    /** Returns a JSON description of Android hardware, BLE, Wi-Fi, and USB OTG capabilities. */
    @JvmStatic
    fun probePlatformStateJson(): String {
        val context = applicationContext ?: return JSONObject()
            .put("bridgeInitialized", false)
            .toString()
        val pm = context.packageManager
        val btAdapter = context.getSystemService(BluetoothManager::class.java)?.adapter
        val usbArray = JSONArray()
        val usbManager = context.getSystemService(UsbManager::class.java)
        if (usbManager != null) {
            for (device in usbManager.deviceList.values.sortedBy { (it.vendorId shl 16) or it.productId }) {
                val item = JSONObject()
                    .put("vendorIdHex", "%04x".format(device.vendorId))
                    .put("productIdHex", "%04x".format(device.productId))
                    .put("hasPermission", usbManager.hasPermission(device))
                    .put("deviceClass", device.deviceClass)
                    .put("interfaceCount", device.interfaceCount)
                device.productName?.let { item.put("productName", it) }
                usbArray.put(item)
            }
        }

        val socModel = if (
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
            Build.SOC_MODEL != Build.UNKNOWN
        ) {
            Build.SOC_MODEL
        } else {
            Build.HARDWARE
        }
        val le2m = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            btAdapter?.isLe2MPhySupported == true
        val leExt = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            btAdapter?.isLeExtendedAdvertisingSupported == true
        val quickShareVer = quickShareVersionName(pm)

        return JSONObject()
            .put("sdkInt", Build.VERSION.SDK_INT)
            .put("manufacturer", Build.MANUFACTURER)
            .put("brand", Build.BRAND)
            .put("model", Build.MODEL)
            .put("device", Build.DEVICE)
            .put("board", Build.BOARD)
            .put("hardware", Build.HARDWARE)
            .put("socModel", socModel)
            .put("bridgeInitialized", isInitialized())
            .put("btleplugScannerInitialized", btleplugScannerInitialized)
            .put("bleScannerReady", isBleScanSupported(context))
            .put("bluetoothPresent", btAdapter != null)
            .put("bluetoothEnabled", btAdapter?.isEnabled == true)
            .put("multipleAdvertisementSupported", btAdapter?.isMultipleAdvertisementSupported == true)
            .put("le2MPhySupported", le2m)
            .put("leExtendedAdvertisingSupported", leExt)
            .put("bleScanPermissionGranted", hasBleScanPermission(context))
            .put("bleAdvertisePermissionGranted", hasBleAdvertisePermission(context))
            .put("wifiDirectSupported", pm.hasSystemFeature(PackageManager.FEATURE_WIFI_DIRECT))
            .put("wifiAwareSupported", isWifiAwareSupported(context))
            .put("usbHostSupported", pm.hasSystemFeature(PackageManager.FEATURE_USB_HOST))
            .put("quickSharePresent", isQuickSharePresent(context, pm))
            .apply {
                if (quickShareVer != null) put("quickShareVersionName", quickShareVer)
            }
            .put("usbDevices", usbArray)
            .toString()
    }

    /** Called from Rust through JNI. Starts framework BLE Continuity scanning. */
    @JvmStatic
    fun startBleScan(): Long {
        lastScanError.remove()
        return try {
            val id = startBleScanChecked()
            refreshPlatformState()
            id
        } catch (error: Throwable) {
            failScan(error.message ?: error.javaClass.simpleName)
        }
    }

    /** Called from Rust through JNI. Stopping an already-stopped scanner ID is harmless. */
    @JvmStatic
    fun stopBleScan(id: Long) {
        val active = scanners.remove(id) ?: return
        val context = applicationContext
        if (context != null && !hasBleScanPermission(context)) return
        try {
            active.scanner.stopScan(active.callback)
        } catch (_: Throwable) {
            // Adapter may have turned off or lost permission.
        }
    }

    /** Called from Rust after a zero result from [startBleScan]. */
    @JvmStatic
    fun takeBleScanError(): String {
        val message = lastScanError.get() ?: "Android BLE scan failed"
        lastScanError.remove()
        return message
    }

    /** Called from Rust through JNI. Returns zero and records an error on failure. */
    @JvmStatic
    fun startBleWakeAdvert(payload: ByteArray): Long {
        lastAdvertiserError.remove()
        return try {
            val id = startBleWakeAdvertChecked(payload)
            refreshPlatformState()
            id
        } catch (error: Throwable) {
            fail(error.message ?: error.javaClass.simpleName)
        }
    }

    /** Called from Rust through JNI. Stopping an already-stopped ID is harmless. */
    @JvmStatic
    fun stopBleWakeAdvert(id: Long) {
        val active = advertisers.remove(id) ?: return
        val context = applicationContext
        if (context != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (
                context.checkSelfPermission(Manifest.permission.BLUETOOTH_ADVERTISE) !=
                PackageManager.PERMISSION_GRANTED
            ) {
                return
            }
        }
        try {
            active.advertiser.stopAdvertising(active.callback)
        } catch (_: Throwable) {
            // The native handle is already consumed. Android also removes an
            // app's advertisements when its process exits.
        }
    }

    /** Called from Rust after a zero result from [startBleWakeAdvert]. */
    @JvmStatic
    fun takeBleWakeAdvertError(): String {
        val message = lastAdvertiserError.get() ?: "Android BLE advertising failed"
        lastAdvertiserError.remove()
        return message
    }

    /** Reports whether runtime USB host permission is granted for `vendorId:productId`. */
    @JvmStatic
    fun hasUsbPermission(vendorId: Int, productId: Int): Boolean {
        val context = applicationContext ?: return false
        val usbManager = context.getSystemService(UsbManager::class.java) ?: return false
        val device = findUsbDevice(usbManager, vendorId, productId) ?: return false
        return usbManager.hasPermission(device)
    }

    /**
     * Prompts the user for USB host permission for `vendorId:productId` when needed.
     * Must not be invoked synchronously on Android's main Looper thread.
     */
    @JvmStatic
    fun requestUsbPermission(vendorId: Int, productId: Int): Boolean {
        lastUsbError.remove()
        val context = applicationContext
            ?: return failUsbBool("AirdropAndroidBridge.init(context) must be called first")
        val usbManager = context.getSystemService(UsbManager::class.java)
            ?: return failUsbBool("UsbManager is unavailable")
        val device = findUsbDevice(usbManager, vendorId, productId)
            ?: return failUsbBool(
                "No attached USB device matching %04x:%04x".format(vendorId, productId),
            )
        if (usbManager.hasPermission(device)) {
            refreshPlatformState()
            return true
        }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            return failUsbBool("requestUsbPermission cannot block the Android main thread")
        }

        val latch = CountDownLatch(1)
        val granted = AtomicBoolean(false)
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(ctx: Context?, intent: Intent?) {
                if (intent?.action != ACTION_USB_PERMISSION) return
                val extraDevice = extractUsbDevice(intent)
                // Dynamic receivers were externally reachable before API 33.
                // Do not trust the broadcast's boolean (or a missing device):
                // bind the response to this request and confirm the permission
                // against UsbManager's OS-owned state.
                if (extraDevice?.deviceId != device.deviceId) return
                granted.set(
                    intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false) &&
                        usbManager.hasPermission(device),
                )
                latch.countDown()
            }
        }

        val filter = IntentFilter(ACTION_USB_PERMISSION)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            @Suppress("DEPRECATION")
            context.registerReceiver(receiver, filter)
        }

        try {
            val permIntent = Intent(ACTION_USB_PERMISSION).setPackage(context.packageName)
            val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                PendingIntent.FLAG_MUTABLE
            } else {
                0
            }
            val pendingIntent = PendingIntent.getBroadcast(context, 0, permIntent, flags)
            usbManager.requestPermission(device, pendingIntent)
            if (!latch.await(USB_PERMISSION_TIMEOUT_SECONDS, TimeUnit.SECONDS)) {
                return failUsbBool("Timed out waiting for Android USB OTG permission prompt")
            }
        } catch (error: Throwable) {
            if (error is InterruptedException) Thread.currentThread().interrupt()
            return failUsbBool(error.message ?: error.javaClass.simpleName)
        } finally {
            try {
                context.unregisterReceiver(receiver)
            } catch (_: Throwable) {
            }
        }

        refreshPlatformState()
        val ok = granted.get()
        if (!ok) {
            lastUsbError.set(
                "User denied USB OTG permission for %04x:%04x".format(vendorId, productId),
            )
        }
        return ok
    }

    /**
     * Opens an attached, permitted USB OTG device matching `vendorId:productId`
     * and returns a detached duplicated file descriptor suitable for
     * `owly_userspace::UsbRadioHandle::open_from_fd`. Returns `-1` on error.
     */
    @JvmStatic
    fun openUsbDeviceFd(vendorId: Int, productId: Int): Int {
        lastUsbError.remove()
        val context = applicationContext
            ?: return failUsbFd("AirdropAndroidBridge.init(context) must be called first")
        val usbManager = context.getSystemService(UsbManager::class.java)
            ?: return failUsbFd("UsbManager is unavailable")
        val device = findUsbDevice(usbManager, vendorId, productId)
            ?: return failUsbFd(
                "No attached USB device matching %04x:%04x".format(vendorId, productId),
            )
        if (!usbManager.hasPermission(device)) {
            return failUsbFd(
                "USB OTG permission not granted for %04x:%04x".format(vendorId, productId),
            )
        }
        val conn = usbManager.openDevice(device)
            ?: return failUsbFd(
                "UsbManager.openDevice returned null for %04x:%04x".format(vendorId, productId),
            )
        val rawFd = conn.fileDescriptor
        if (rawFd < 0) {
            conn.close()
            return failUsbFd("UsbDeviceConnection returned invalid file descriptor")
        }
        val detachedFd = try {
            ParcelFileDescriptor.fromFd(rawFd).detachFd()
        } catch (error: Throwable) {
            conn.close()
            return failUsbFd(error.message ?: "Failed to duplicate USB OTG file descriptor")
        }
        openUsbConnections[detachedFd] = conn
        refreshPlatformState()
        return detachedFd
    }

    /** Releases the retained [UsbDeviceConnection] previously returned as [fd] by [openUsbDeviceFd]. */
    @JvmStatic
    fun closeUsbDeviceFd(fd: Int) {
        val conn = openUsbConnections.remove(fd) ?: return
        try {
            conn.close()
        } catch (_: Throwable) {
        }
        refreshPlatformState()
    }

    /** Called after `-1` from [openUsbDeviceFd] or `false` from [requestUsbPermission]. */
    @JvmStatic
    fun takeUsbError(): String {
        val message = lastUsbError.get() ?: "Android USB OTG operation failed"
        lastUsbError.remove()
        return message
    }

    private fun startBleScanChecked(): Long {
        val context = applicationContext
            ?: return failScan("AirdropAndroidBridge.init(context) must be called first")
        if (!hasBleScanPermission(context)) {
            return failScan("Bluetooth LE scan runtime permission is not granted")
        }
        val manager = context.getSystemService(BluetoothManager::class.java)
            ?: return failScan("BluetoothManager is unavailable")
        val adapter = manager.adapter ?: return failScan("Bluetooth adapter is unavailable")
        if (!adapter.isEnabled) return failScan("Bluetooth is disabled")
        val scanner = adapter.bluetoothLeScanner
            ?: return failScan("BluetoothLeScanner is unavailable")

        val failLatch = CountDownLatch(1)
        val startError = AtomicReference<String?>(null)
        val callback = object : ScanCallback() {
            override fun onScanResult(callbackType: Int, result: ScanResult) {
                emitScanResult(context, result)
            }

            override fun onBatchScanResults(results: MutableList<ScanResult>) {
                for (result in results) {
                    emitScanResult(context, result)
                }
            }

            override fun onScanFailed(errorCode: Int) {
                val msg = scanFailure(errorCode)
                lastScanError.set(msg)
                startError.set(msg)
                failLatch.countDown()
            }
        }

        val settingsBuilder = ScanSettings.Builder()
            .setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY)
            .setReportDelay(0L)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            settingsBuilder.setLegacy(false)
        }

        try {
            scanner.startScan(null, settingsBuilder.build(), callback)
        } catch (sec: SecurityException) {
            return failScan(sec.message ?: "Bluetooth scan permission denied")
        } catch (error: Throwable) {
            return failScan(error.message ?: error.javaClass.simpleName)
        }

        try {
            if (failLatch.await(SCAN_VERIFY_MILLIS, TimeUnit.MILLISECONDS)) {
                startError.get()?.let { msg ->
                    try {
                        scanner.stopScan(callback)
                    } catch (_: Throwable) {
                    }
                    return failScan(msg)
                }
            }
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
            try {
                scanner.stopScan(callback)
            } catch (_: Throwable) {
            }
            return failScan("Interrupted while starting Android BLE scanner")
        }

        val id = nextScannerId.getAndIncrement()
        scanners[id] = ActiveScanner(scanner, callback)
        return id
    }

    private fun emitScanResult(context: Context, result: ScanResult) {
        val device = result.device ?: return
        val address = device.address ?: return
        val scanRecord = result.scanRecord
        val appleData = scanRecord?.getManufacturerSpecificData(APPLE_COMPANY_ID)?.copyOf()
        val hasConnect = Build.VERSION.SDK_INT < Build.VERSION_CODES.S ||
            context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) ==
            PackageManager.PERMISSION_GRANTED
        val name = scanRecord?.deviceName ?: if (hasConnect) {
            try {
                device.name
            } catch (_: SecurityException) {
                null
            }
        } else {
            null
        }
        try {
            nativeOnBleScanResult(address, name, result.rssi, appleData)
        } catch (_: UnsatisfiedLinkError) {
        }
    }

    private fun startBleWakeAdvertChecked(payload: ByteArray): Long {
        if (payload.size != AIRDROP_V3_PAYLOAD_BYTES) {
            return fail(
                "AirDrop v3 BLE payload must be $AIRDROP_V3_PAYLOAD_BYTES bytes " +
                    "(received ${payload.size})",
            )
        }

        val context = applicationContext
            ?: return fail("AirdropAndroidBridge.init(context) must be called first")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (
                context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) !=
                PackageManager.PERMISSION_GRANTED
            ) {
                return fail("BLUETOOTH_CONNECT permission is not granted")
            }
            if (
                context.checkSelfPermission(Manifest.permission.BLUETOOTH_ADVERTISE) !=
                PackageManager.PERMISSION_GRANTED
            ) {
                return fail("BLUETOOTH_ADVERTISE permission is not granted")
            }
        }

        val manager = context.getSystemService(BluetoothManager::class.java)
            ?: return fail("BluetoothManager is unavailable")
        val adapter = manager.adapter ?: return fail("Bluetooth adapter is unavailable")
        if (!adapter.isEnabled) return fail("Bluetooth is disabled")
        if (!adapter.isMultipleAdvertisementSupported) {
            return fail("Bluetooth adapter does not support LE peripheral advertising")
        }
        val advertiser = adapter.bluetoothLeAdvertiser
            ?: return fail("Bluetooth LE advertiser is unavailable")

        val startLatch = CountDownLatch(1)
        val startError = AtomicReference<String?>(null)
        val callback = object : AdvertiseCallback() {
            override fun onStartSuccess(settingsInEffect: AdvertiseSettings) {
                startLatch.countDown()
            }

            override fun onStartFailure(errorCode: Int) {
                startError.set(advertiseFailure(errorCode))
                startLatch.countDown()
            }
        }
        val settings = AdvertiseSettings.Builder()
            .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_LATENCY)
            .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_HIGH)
            .setConnectable(true)
            .setTimeout(0)
            .build()
        val data = AdvertiseData.Builder()
            .setIncludeDeviceName(false)
            .setIncludeTxPowerLevel(false)
            .addManufacturerData(APPLE_COMPANY_ID, payload.copyOf())
            .build()

        advertiser.startAdvertising(settings, data, callback)
        val started = try {
            startLatch.await(START_TIMEOUT_SECONDS, TimeUnit.SECONDS)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
            advertiser.stopAdvertising(callback)
            return fail("Interrupted while waiting for Android BLE advertiser startup")
        }
        if (!started) {
            advertiser.stopAdvertising(callback)
            return fail("Timed out waiting for Android BLE advertiser startup")
        }
        startError.get()?.let { message ->
            advertiser.stopAdvertising(callback)
            return fail(message)
        }

        val id = nextAdvertiserId.getAndIncrement()
        advertisers[id] = ActiveAdvertiser(advertiser, callback)
        return id
    }

    private fun hasBleScanPermission(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            return context.checkSelfPermission(Manifest.permission.BLUETOOTH_SCAN) ==
                PackageManager.PERMISSION_GRANTED
        }
        val fine = context.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION) ==
            PackageManager.PERMISSION_GRANTED
        val coarse = Build.VERSION.SDK_INT < Build.VERSION_CODES.Q &&
            context.checkSelfPermission(Manifest.permission.ACCESS_COARSE_LOCATION) ==
            PackageManager.PERMISSION_GRANTED
        return fine || coarse
    }

    private fun hasBleAdvertisePermission(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return true
        return context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) ==
            PackageManager.PERMISSION_GRANTED &&
            context.checkSelfPermission(Manifest.permission.BLUETOOTH_ADVERTISE) ==
            PackageManager.PERMISSION_GRANTED
    }

    private fun findUsbDevice(
        usbManager: UsbManager,
        vendorId: Int,
        productId: Int,
    ): UsbDevice? = usbManager.deviceList.values.firstOrNull {
        it.vendorId == vendorId && it.productId == productId
    }

    private fun extractUsbDevice(intent: Intent): UsbDevice? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(UsbManager.EXTRA_DEVICE, UsbDevice::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra(UsbManager.EXTRA_DEVICE)
        }

    private fun quickShareVersionName(pm: PackageManager): String? = try {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            pm.getPackageInfo(GMS_PACKAGE, PackageManager.PackageInfoFlags.of(0)).versionName
        } else {
            @Suppress("DEPRECATION")
            pm.getPackageInfo(GMS_PACKAGE, 0).versionName
        }
    } catch (_: Throwable) {
        null
    }

    private fun queryActivities(pm: PackageManager, intent: Intent) =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            pm.queryIntentActivities(intent, PackageManager.ResolveInfoFlags.of(0))
        } else {
            @Suppress("DEPRECATION")
            pm.queryIntentActivities(intent, 0)
        }

    private fun isQuickSharePresent(context: Context, pm: PackageManager): Boolean {
        val component = runCatching {
            Settings.Secure.getString(context.contentResolver, "nearby_sharing_component")
        }.getOrNull()
        if (!component.isNullOrBlank()) return true

        val candidates = listOf(
            Intent(Intent.ACTION_SEND).setType("*/*").setPackage(GMS_PACKAGE),
            Intent("com.google.android.gms.SHARE_NEARBY").setType("*/*").setPackage(GMS_PACKAGE),
            Intent("com.google.android.gms.nearby.QUICK_SHARE").setPackage(GMS_PACKAGE),
        )
        return candidates.any { queryActivities(pm, it).isNotEmpty() }
    }

    private fun fail(message: String): Long {
        lastAdvertiserError.set(message)
        return 0
    }

    private fun failScan(message: String): Long {
        lastScanError.set(message)
        return 0
    }

    private fun failUsbFd(message: String): Int {
        lastUsbError.set(message)
        return -1
    }

    private fun failUsbBool(message: String): Boolean {
        lastUsbError.set(message)
        return false
    }

    private fun advertiseFailure(errorCode: Int): String = when (errorCode) {
        AdvertiseCallback.ADVERTISE_FAILED_ALREADY_STARTED ->
            "Android BLE advertisement was already started"
        AdvertiseCallback.ADVERTISE_FAILED_DATA_TOO_LARGE ->
            "Android BLE advertisement data is too large"
        AdvertiseCallback.ADVERTISE_FAILED_FEATURE_UNSUPPORTED ->
            "Android BLE peripheral advertising is unsupported"
        AdvertiseCallback.ADVERTISE_FAILED_INTERNAL_ERROR ->
            "Android BLE advertiser reported an internal error"
        AdvertiseCallback.ADVERTISE_FAILED_TOO_MANY_ADVERTISERS ->
            "Android has no free BLE advertiser slots"
        else -> "Android BLE advertiser failed with error code $errorCode"
    }

    private fun scanFailure(errorCode: Int): String = when (errorCode) {
        ScanCallback.SCAN_FAILED_ALREADY_STARTED ->
            "Android BLE scan was already started"
        ScanCallback.SCAN_FAILED_APPLICATION_REGISTRATION_FAILED ->
            "Android BLE scanner application registration failed"
        ScanCallback.SCAN_FAILED_INTERNAL_ERROR ->
            "Android BLE scanner reported an internal error"
        ScanCallback.SCAN_FAILED_FEATURE_UNSUPPORTED ->
            "Android BLE scanning feature is unsupported"
        ScanCallback.SCAN_FAILED_OUT_OF_HARDWARE_RESOURCES ->
            "Android BLE scanner exhausted hardware filter slots"
        ScanCallback.SCAN_FAILED_SCANNING_TOO_FREQUENTLY ->
            "Android BLE scanner throttled due to excessive restarts"
        else -> "Android BLE scanner failed with error code $errorCode"
    }
}
