package com.manymath.airdrop

import android.Manifest
import android.bluetooth.BluetoothManager
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

/**
 * Initializes btleplug and supplies the Android BLE peripheral APIs used by
 * `AirdropTransfer.startBleWakeAdvert`.
 *
 * Copy this file into the host app module. Call [initScanner] before scanning,
 * or [init] when only wake advertising is needed. The bridge retains only the
 * application context.
 */
object AirdropAndroidBridge {
    private const val APPLE_COMPANY_ID = 0x004c
    private const val AIRDROP_V3_PAYLOAD_BYTES = 20
    private const val START_TIMEOUT_SECONDS = 5L

    @Volatile
    private var loaded: Boolean = false

    @Volatile
    private var applicationContext: Context? = null

    @Volatile
    private var scannerInitialized: Boolean = false

    private val nextAdvertiserId = AtomicLong(1)
    private val advertisers = ConcurrentHashMap<Long, ActiveAdvertiser>()
    private val lastAdvertiserError = ThreadLocal<String>()

    private data class ActiveAdvertiser(
        val advertiser: android.bluetooth.le.BluetoothLeAdvertiser,
        val callback: AdvertiseCallback,
    )

    @JvmStatic
    external fun nativeInit(): Boolean

    @JvmStatic
    external fun nativeInitScanner(): Boolean

    @JvmStatic
    @Synchronized
    fun init(context: Context): Boolean {
        applicationContext = context.applicationContext
        if (!loaded) {
            System.loadLibrary("airdrop_cli")
            loaded = true
        }
        if (!nativeInit()) return false

        // Preserve the original one-call scanner setup when btleplug's Java
        // helpers are bundled, but do not make those optional helpers a
        // prerequisite for framework-native BLE advertising.
        scannerInitialized = nativeInitScanner()
        return true
    }

    /**
     * Initializes the btleplug scanner helpers and reports their status.
     * Advertising-only hosts may call [init] instead.
     */
    @JvmStatic
    @Synchronized
    fun initScanner(context: Context): Boolean {
        if (!init(context)) return false
        return scannerInitialized
    }

    /** Reports whether [init] succeeded and an application context is retained. */
    @JvmStatic
    fun isInitialized(): Boolean = loaded && applicationContext != null

    /** Reports whether the optional btleplug scanner helpers initialized cleanly. */
    @JvmStatic
    fun isScannerInitialized(): Boolean = scannerInitialized

    /** Reports whether Bluetooth is enabled and supports LE peripheral advertising. */
    @JvmStatic
    fun isBleWakeSupported(context: Context): Boolean {
        val manager = context.getSystemService(BluetoothManager::class.java) ?: return false
        val adapter = manager.adapter ?: return false
        return adapter.isEnabled && adapter.isMultipleAdvertisementSupported
    }

    /** Called from Rust through JNI. Returns zero and records an error on failure. */
    @JvmStatic
    fun startBleWakeAdvert(payload: ByteArray): Long {
        lastAdvertiserError.remove()
        return try {
            startBleWakeAdvertChecked(payload)
        } catch (error: Throwable) {
            fail(error.message ?: error.javaClass.simpleName)
        }
    }

    /** Called from Rust through JNI. Stopping an already-stopped ID is harmless. */
    @JvmStatic
    fun stopBleWakeAdvert(id: Long) {
        val active = advertisers.remove(id) ?: return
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

    private fun fail(message: String): Long {
        lastAdvertiserError.set(message)
        return 0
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
}
