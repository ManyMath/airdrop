package com.manymath.bluetooth_flutter;

import android.Manifest;
import android.annotation.SuppressLint;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothManager;
import android.bluetooth.le.AdvertiseCallback;
import android.bluetooth.le.AdvertiseData;
import android.bluetooth.le.AdvertiseSettings;
import android.bluetooth.le.BluetoothLeAdvertiser;
import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.ParcelUuid;

import org.json.JSONArray;
import org.json.JSONObject;

import java.nio.charset.StandardCharsets;
import java.util.Iterator;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Android BLE peripheral advertising helper reached from Rust (`bluetooth_core`)
 * over JNI. Uses only the Android framework SDK so standalone non-Flutter Android
 * hosts (such as `airdrop`) can bundle this file directly without Flutter.
 */
@SuppressWarnings("unused") // Invoked from native code over JNI.
public final class BleAdvertiser {
  private static final long START_TIMEOUT_SECONDS = 5L;
  private static final int LEGACY_MAX_BYTES = 31;

  private static volatile Context appContext;
  private static final AtomicLong nextId = new AtomicLong(1);
  private static final ConcurrentHashMap<Long, ActiveAdvertiser> active =
      new ConcurrentHashMap<>();
  private static final ThreadLocal<String> lastError = new ThreadLocal<>();

  // Tracks temporary adapter-name overrides when an advertisement specifies a
  // custom `local_name`, so stopping restores the user's previous Bluetooth name.
  private static final Object nameLock = new Object();
  private static String savedOriginalName;
  private static long nameOwnerId;

  private BleAdvertiser() {}

  private static final class ActiveAdvertiser {
    final BluetoothLeAdvertiser advertiser;
    final AdvertiseCallback callback;

    ActiveAdvertiser(BluetoothLeAdvertiser advertiser, AdvertiseCallback callback) {
      this.advertiser = advertiser;
      this.callback = callback;
    }
  }

  /** Stores the application context. Safe to call multiple times. */
  public static void init(Context context) {
    if (context != null) {
      appContext = context.getApplicationContext();
    }
  }

  /** Returns a JSON description of Android BLE advertising capabilities. */
  @SuppressLint("MissingPermission")
  public static String capabilitiesJson() {
    JSONObject out = new JSONObject();
    try {
      Context context = appContext;
      if (context == null) {
        out.put("adapterPresent", false);
        out.put("bluetoothEnabled", JSONObject.NULL);
        out.put("multipleAdvertisementSupported", false);
        out.put("extendedAdvertisingSupported", false);
        out.put("permissionGranted", false);
        out.put("note", "BleAdvertiser.init(context) has not been called");
        return out.toString();
      }

      BluetoothManager manager = context.getSystemService(BluetoothManager.class);
      BluetoothAdapter adapter = manager != null ? manager.getAdapter() : null;
      boolean adapterPresent = adapter != null;
      boolean enabled = false;
      boolean multiAdv = false;
      boolean extended = false;
      if (adapter != null) {
        try {
          enabled = adapter.isEnabled();
          multiAdv = adapter.isMultipleAdvertisementSupported();
          if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            extended = adapter.isLeExtendedAdvertisingSupported();
          }
        } catch (SecurityException ignored) {
          // Reported through permissionGranted below.
        }
      }

      out.put("adapterPresent", adapterPresent);
      out.put("bluetoothEnabled", adapterPresent ? enabled : JSONObject.NULL);
      out.put("multipleAdvertisementSupported", multiAdv);
      out.put("extendedAdvertisingSupported", extended);
      out.put("permissionGranted", hasAdvertisePermission(context));
      if (adapterPresent && !multiAdv) {
        out.put("note", "Bluetooth adapter does not support LE peripheral advertising");
      }
    } catch (Throwable t) {
      try {
        out.put("adapterPresent", false);
        out.put("multipleAdvertisementSupported", false);
        out.put("extendedAdvertisingSupported", false);
        out.put("permissionGranted", false);
        out.put("note", t.getMessage() != null ? t.getMessage() : t.getClass().getSimpleName());
      } catch (Throwable ignored) {
      }
    }
    return out.toString();
  }

  /**
   * Starts advertising from the canonical `Advertisement` JSON string.
   * Returns an opaque ID (> 0) once Android confirms startup, or 0 on error
   * (retrieve the tagged message via {@link #takeLastError()}).
   */
  public static long startAdvertising(String configJson) {
    lastError.remove();
    try {
      return startAdvertisingChecked(configJson);
    } catch (SecurityException sec) {
      return fail("not_allowed", sec.getMessage() != null ? sec.getMessage() : "Bluetooth advertising permission denied");
    } catch (Throwable t) {
      return fail("internal", t.getMessage() != null ? t.getMessage() : t.getClass().getSimpleName());
    }
  }

  /** Stops an active advertisement by ID. Harmless when already stopped. */
  @SuppressLint("MissingPermission")
  public static void stopAdvertising(long id) {
    ActiveAdvertiser entry = active.remove(id);
    restoreAdapterNameIfOwned(id);
    if (entry == null) return;
    Context context = appContext;
    if (context != null && !hasAdvertisePermission(context)) return;
    try {
      entry.advertiser.stopAdvertising(entry.callback);
    } catch (Throwable ignored) {
      // Adapter may have powered off or permission may have been revoked.
    }
  }

  /** Returns and clears the most recent tagged error string on the calling thread. */
  public static String takeLastError() {
    String msg = lastError.get();
    lastError.remove();
    return msg != null ? msg : "internal:Android BLE advertising failed";
  }

  @SuppressLint("MissingPermission")
  private static long startAdvertisingChecked(String configJson) throws Exception {
    Context context = appContext;
    if (context == null) {
      return fail("internal", "BleAdvertiser.init(context) must be called first");
    }

    JSONObject cfg = new JSONObject(configJson);
    String localName = cfg.isNull("local_name") ? null : cfg.optString("local_name", null);
    boolean includeDeviceName = cfg.optBoolean("include_device_name", false);
    boolean wantName = localName != null || includeDeviceName;

    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
      if (context.checkSelfPermission(Manifest.permission.BLUETOOTH_ADVERTISE)
          != PackageManager.PERMISSION_GRANTED) {
        return fail("not_allowed", "BLUETOOTH_ADVERTISE permission is not granted");
      }
      if (wantName
          && context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT)
              != PackageManager.PERMISSION_GRANTED) {
        return fail("not_allowed", "BLUETOOTH_CONNECT permission is not granted");
      }
    }

    BluetoothManager manager = context.getSystemService(BluetoothManager.class);
    if (manager == null) {
      return fail("unsupported", "BluetoothManager is unavailable");
    }
    BluetoothAdapter adapter = manager.getAdapter();
    if (adapter == null) {
      return fail("unsupported", "no Bluetooth adapter found");
    }
    if (!adapter.isEnabled()) {
      return fail("bluetooth_off", "Bluetooth is off");
    }
    if (!adapter.isMultipleAdvertisementSupported()) {
      return fail("unsupported", "Bluetooth adapter does not support BLE peripheral advertising");
    }
    BluetoothLeAdvertiser advertiser = adapter.getBluetoothLeAdvertiser();
    if (advertiser == null) {
      return fail("unsupported", "BluetoothLeAdvertiser is unavailable");
    }

    boolean connectable = cfg.isNull("connectable") || cfg.optBoolean("connectable", true);
    int intervalMs = cfg.isNull("interval_ms") ? -1 : cfg.optInt("interval_ms", -1);
    int advertiseMode;
    if (intervalMs > 0 && intervalMs <= 160) {
      advertiseMode = AdvertiseSettings.ADVERTISE_MODE_LOW_LATENCY;
    } else if (intervalMs > 600) {
      advertiseMode = AdvertiseSettings.ADVERTISE_MODE_LOW_POWER;
    } else {
      advertiseMode = AdvertiseSettings.ADVERTISE_MODE_BALANCED;
    }

    AdvertiseSettings settings =
        new AdvertiseSettings.Builder()
            .setAdvertiseMode(advertiseMode)
            .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_HIGH)
            .setConnectable(connectable)
            .setTimeout(0)
            .build();

    AdvertiseData.Builder primaryBuilder =
        new AdvertiseData.Builder().setIncludeTxPowerLevel(false);

    int estimatedPrimary = connectable ? 3 : 0;

    JSONArray serviceUuids = cfg.optJSONArray("service_uuids");
    if (serviceUuids != null) {
      for (int i = 0; i < serviceUuids.length(); i++) {
        String uuidStr = serviceUuids.getString(i);
        ParcelUuid pu = ParcelUuid.fromString(uuidStr);
        primaryBuilder.addServiceUuid(pu);
        estimatedPrimary += is16BitSigUuid(uuidStr) ? 4 : 18;
      }
    }

    JSONObject mfrObj = cfg.optJSONObject("manufacturer_data");
    if (mfrObj != null) {
      Iterator<String> keys = mfrObj.keys();
      while (keys.hasNext()) {
        String key = keys.next();
        int companyId = parseCompanyId(key);
        byte[] payload = jsonByteArray(mfrObj.getJSONArray(key));
        primaryBuilder.addManufacturerData(companyId, payload);
        estimatedPrimary += 4 + payload.length;
      }
    }

    JSONObject svcDataObj = cfg.optJSONObject("service_data");
    if (svcDataObj != null) {
      Iterator<String> keys = svcDataObj.keys();
      while (keys.hasNext()) {
        String uuidStr = keys.next();
        ParcelUuid pu = ParcelUuid.fromString(uuidStr);
        byte[] payload = jsonByteArray(svcDataObj.getJSONArray(uuidStr));
        primaryBuilder.addServiceData(pu, payload);
        estimatedPrimary += (is16BitSigUuid(uuidStr) ? 4 : 18) + payload.length;
      }
    }

    long id = nextId.getAndIncrement();
    boolean appliedCustomName = false;
    if (localName != null) {
      synchronized (nameLock) {
        String currentName = adapter.getName();
        if (savedOriginalName == null && currentName != null) {
          savedOriginalName = currentName;
        }
        if (!localName.equals(currentName)) {
          if (!adapter.setName(localName)) {
            return fail("not_allowed", "Android refused to set the Bluetooth adapter local name");
          }
          // Give the Bluetooth service a moment to propagate the updated name
          // before building the advertisement packet.
          try {
            Thread.sleep(60L);
          } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
          }
          nameOwnerId = id;
          appliedCustomName = true;
        } else {
          nameOwnerId = id;
          appliedCustomName = true;
        }
      }
    }

    String effectiveName = localName != null ? localName : (wantName ? adapter.getName() : null);
    int nameBytes =
        effectiveName != null
            ? 2 + effectiveName.getBytes(StandardCharsets.UTF_8).length
            : 2 + 12;

    AdvertiseData scanResponse = null;
    if (wantName) {
      boolean hasOtherPayload = estimatedPrimary > (connectable ? 3 : 0);
      if (hasOtherPayload && (estimatedPrimary + nameBytes > LEGACY_MAX_BYTES)) {
        primaryBuilder.setIncludeDeviceName(false);
        scanResponse =
            new AdvertiseData.Builder()
                .setIncludeDeviceName(true)
                .setIncludeTxPowerLevel(false)
                .build();
      } else {
        primaryBuilder.setIncludeDeviceName(true);
      }
    } else {
      primaryBuilder.setIncludeDeviceName(false);
    }

    AdvertiseData primaryData = primaryBuilder.build();

    CountDownLatch latch = new CountDownLatch(1);
    AtomicReference<String> startErr = new AtomicReference<>(null);
    AdvertiseCallback callback =
        new AdvertiseCallback() {
          @Override
          public void onStartSuccess(AdvertiseSettings settingsInEffect) {
            latch.countDown();
          }

          @Override
          public void onStartFailure(int errorCode) {
            startErr.set(advertiseFailure(errorCode));
            latch.countDown();
          }
        };

    try {
      if (scanResponse != null) {
        advertiser.startAdvertising(settings, primaryData, scanResponse, callback);
      } else {
        advertiser.startAdvertising(settings, primaryData, callback);
      }
    } catch (SecurityException sec) {
      if (appliedCustomName) restoreAdapterNameIfOwned(id);
      return fail(
          "not_allowed",
          sec.getMessage() != null ? sec.getMessage() : "Bluetooth advertising permission denied");
    } catch (Throwable t) {
      if (appliedCustomName) restoreAdapterNameIfOwned(id);
      return fail("internal", t.getMessage() != null ? t.getMessage() : t.getClass().getSimpleName());
    }

    boolean completed;
    try {
      completed = latch.await(START_TIMEOUT_SECONDS, TimeUnit.SECONDS);
    } catch (InterruptedException e) {
      Thread.currentThread().interrupt();
      safeStop(advertiser, callback);
      if (appliedCustomName) restoreAdapterNameIfOwned(id);
      return fail("timeout", "interrupted while waiting for Android BLE advertiser startup");
    }

    if (!completed) {
      safeStop(advertiser, callback);
      if (appliedCustomName) restoreAdapterNameIfOwned(id);
      return fail("timeout", "timed out waiting for Android BLE advertiser startup");
    }

    String failure = startErr.get();
    if (failure != null) {
      safeStop(advertiser, callback);
      if (appliedCustomName) restoreAdapterNameIfOwned(id);
      lastError.set(failure);
      return 0;
    }

    active.put(id, new ActiveAdvertiser(advertiser, callback));
    return id;
  }

  @SuppressLint("MissingPermission")
  private static void safeStop(BluetoothLeAdvertiser advertiser, AdvertiseCallback callback) {
    try {
      advertiser.stopAdvertising(callback);
    } catch (Throwable ignored) {
    }
  }

  @SuppressLint("MissingPermission")
  private static void restoreAdapterNameIfOwned(long id) {
    synchronized (nameLock) {
      if (nameOwnerId != id || savedOriginalName == null) return;
      String toRestore = savedOriginalName;
      savedOriginalName = null;
      nameOwnerId = 0;
      Context context = appContext;
      if (context == null) return;
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
          && context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT)
              != PackageManager.PERMISSION_GRANTED) {
        return;
      }
      try {
        BluetoothManager manager = context.getSystemService(BluetoothManager.class);
        BluetoothAdapter adapter = manager != null ? manager.getAdapter() : null;
        if (adapter != null && adapter.isEnabled()) {
          adapter.setName(toRestore);
        }
      } catch (Throwable ignored) {
      }
    }
  }

  private static boolean hasAdvertisePermission(Context context) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return true;
    return context.checkSelfPermission(Manifest.permission.BLUETOOTH_ADVERTISE)
        == PackageManager.PERMISSION_GRANTED;
  }

  private static int parseCompanyId(String key) {
    String trimmed = key.trim();
    if (trimmed.startsWith("0x") || trimmed.startsWith("0X")) {
      return Integer.parseInt(trimmed.substring(2), 16);
    }
    return Integer.parseInt(trimmed, 10);
  }

  private static byte[] jsonByteArray(JSONArray array) throws Exception {
    byte[] out = new byte[array.length()];
    for (int i = 0; i < array.length(); i++) {
      out[i] = (byte) (array.getInt(i) & 0xff);
    }
    return out;
  }

  private static boolean is16BitSigUuid(String uuid) {
    String lower = uuid.toLowerCase();
    return lower.length() == 36
        && lower.startsWith("0000")
        && lower.endsWith("-0000-1000-8000-00805f9b34fb");
  }

  private static long fail(String tag, String message) {
    lastError.set(tag + ":" + message);
    return 0;
  }

  private static String advertiseFailure(int errorCode) {
    switch (errorCode) {
      case AdvertiseCallback.ADVERTISE_FAILED_ALREADY_STARTED:
        return "busy:Android BLE advertisement was already started";
      case AdvertiseCallback.ADVERTISE_FAILED_DATA_TOO_LARGE:
        return "invalid_data:Android BLE advertisement data exceeds legacy packet size limit";
      case AdvertiseCallback.ADVERTISE_FAILED_FEATURE_UNSUPPORTED:
        return "unsupported:Android BLE peripheral advertising is unsupported";
      case AdvertiseCallback.ADVERTISE_FAILED_TOO_MANY_ADVERTISERS:
        return "busy:Android has no free BLE advertiser slots";
      case AdvertiseCallback.ADVERTISE_FAILED_INTERNAL_ERROR:
        return "internal:Android BLE advertiser reported an internal error";
      default:
        return "internal:Android BLE advertiser failed with error code " + errorCode;
    }
  }
}
