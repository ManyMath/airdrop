//! Android JNI entry points for zero-dependency BLE Continuity scanning,
//! `btleplug` fallback init, BLE peripheral wake advertising, and USB OTG fd handoff.

use std::ffi::c_void;
use std::sync::OnceLock;

use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jbyteArray, jint, jlong, JNI_FALSE, JNI_TRUE, JNI_VERSION_1_6};
use jni::{JNIEnv, JavaVM};

use crate::set_last_error;

static JAVA_VM: OnceLock<JavaVM> = OnceLock::new();
static BRIDGE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// Captures the VM when Android loads the library through
/// `System.loadLibrary("airdrop_cli")`.
#[no_mangle]
pub extern "system" fn JNI_OnLoad(vm: JavaVM, _reserved: *mut c_void) -> jint {
    let _ = JAVA_VM.set(vm);
    JNI_VERSION_1_6
}

/// Explicit initialization hook for `AirdropAndroidBridge.init(context)`.
#[no_mangle]
pub extern "system" fn Java_com_manymath_airdrop_AirdropAndroidBridge_nativeInit(
    env: JNIEnv,
    class: JClass,
) -> jboolean {
    if JAVA_VM.get().is_none() {
        match env.get_java_vm() {
            Ok(vm) => {
                let _ = JAVA_VM.set(vm);
            }
            Err(e) => {
                set_last_error(format!("Android JavaVM lookup: {e}"));
                return JNI_FALSE;
            }
        }
    }
    if BRIDGE_CLASS.get().is_none() {
        match env.new_global_ref(class) {
            Ok(class) => {
                let _ = BRIDGE_CLASS.set(class);
            }
            Err(e) => {
                set_last_error(format!("Android bridge class reference: {e}"));
                return JNI_FALSE;
            }
        }
    }
    JNI_TRUE
}

fn clear_pending_exception(env: &JNIEnv<'_>) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

/// Optional scanner initialization for hosts that bundle btleplug's Java
/// helper classes. Framework BLE scanning and advertising do not depend on this.
#[no_mangle]
pub extern "system" fn Java_com_manymath_airdrop_AirdropAndroidBridge_nativeInitScanner(
    env: JNIEnv,
    _class: JClass,
) -> jboolean {
    match btleplug::platform::init(&env) {
        Ok(()) => JNI_TRUE,
        Err(e) => {
            // JNI class lookup failures leave a pending exception. Kotlin's
            // Boolean API must return false rather than unexpectedly throwing.
            clear_pending_exception(&env);
            set_last_error(format!("btleplug android init: {e}"));
            JNI_FALSE
        }
    }
}

/// Receives BLE scan advertisements from Kotlin `BluetoothLeScanner` and
/// updates the shared Continuity scanner cache.
#[no_mangle]
pub extern "system" fn Java_com_manymath_airdrop_AirdropAndroidBridge_nativeOnBleScanResult(
    env: JNIEnv,
    _class: JClass,
    id: JString,
    name: JString,
    rssi: jint,
    apple_data: jbyteArray,
) {
    if id.is_null() {
        return;
    }
    let id_str = match env.get_string(id) {
        Ok(s) => String::from(s),
        Err(_) => {
            clear_pending_exception(&env);
            return;
        }
    };
    let name_opt = if name.is_null() {
        None
    } else {
        match env.get_string(name) {
            Ok(s) => Some(String::from(s)),
            Err(_) => {
                clear_pending_exception(&env);
                None
            }
        }
    };
    let manufacturer_data = if apple_data.is_null() {
        Vec::new()
    } else {
        match env.convert_byte_array(apple_data) {
            Ok(bytes) => bytes,
            Err(_) => {
                clear_pending_exception(&env);
                Vec::new()
            }
        }
    };
    let clamped_rssi = rssi.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
    crate::scanner::record_android_scan_result(id_str, name_opt, clamped_rssi, manufacturer_data);
}

/// Returns `true` when `AirdropAndroidBridge.init(context)` has registered the bridge class.
pub(crate) fn is_bridge_ready() -> bool {
    JAVA_VM.get().is_some() && BRIDGE_CLASS.get().is_some()
}

fn bridge_env<'a>() -> Result<(jni::AttachGuard<'a>, &'static GlobalRef), String> {
    let vm = JAVA_VM
        .get()
        .ok_or_else(|| "AirdropAndroidBridge.init(context) must be called first".to_string())?;
    let bridge = BRIDGE_CLASS
        .get()
        .ok_or_else(|| "AirdropAndroidBridge.init(context) must be called first".to_string())?;
    let env = vm
        .attach_current_thread()
        .map_err(|e| format!("attach Android JNI thread: {e}"))?;
    Ok((env, bridge))
}

/// Kotlin-owned Android BLE scanner, referenced by an opaque numeric ID.
pub(crate) struct AndroidBleScanner {
    id: jlong,
}

impl AndroidBleScanner {
    pub(crate) fn start() -> Result<Self, String> {
        let (env, bridge) = bridge_env()?;
        let id = env
            .call_static_method(JClass::from(bridge.as_obj()), "startBleScan", "()J", &[])
            .and_then(|value| value.j())
            .map_err(|e| {
                clear_pending_exception(&env);
                format!("start Android BLE scanner: {e}")
            })?;
        if id == 0 {
            return Err(take_string_error(
                &env,
                bridge,
                "takeBleScanError",
                "Android BLE scanner failed without an error message",
            ));
        }
        Ok(Self { id })
    }

    pub(crate) fn stop(self) -> Result<(), String> {
        let (env, bridge) = bridge_env()?;
        env.call_static_method(
            JClass::from(bridge.as_obj()),
            "stopBleScan",
            "(J)V",
            &[JValue::Long(self.id)],
        )
        .and_then(|value| value.v())
        .map_err(|e| {
            clear_pending_exception(&env);
            format!("stop Android BLE scanner: {e}")
        })
    }
}

/// Kotlin-owned Android BLE advertiser, referenced by an opaque numeric ID.
pub(crate) struct AndroidBleAdvertiser {
    id: jlong,
}

impl AndroidBleAdvertiser {
    pub(crate) fn start(payload: &[u8]) -> Result<Self, String> {
        let (env, bridge) = bridge_env()?;
        let payload = env.byte_array_from_slice(payload).map_err(|e| {
            clear_pending_exception(&env);
            format!("create Android BLE payload: {e}")
        })?;
        let payload = JObject::from(payload);
        let id = env
            .call_static_method(
                JClass::from(bridge.as_obj()),
                "startBleWakeAdvert",
                "([B)J",
                &[JValue::Object(payload)],
            )
            .and_then(|value| value.j())
            .map_err(|e| {
                clear_pending_exception(&env);
                format!("start Android BLE advertiser: {e}")
            })?;
        if id == 0 {
            return Err(take_string_error(
                &env,
                bridge,
                "takeBleWakeAdvertError",
                "Android BLE advertiser failed without an error message",
            ));
        }
        Ok(Self { id })
    }

    pub(crate) fn stop(self) -> Result<(), String> {
        let (env, bridge) = bridge_env()?;
        env.call_static_method(
            JClass::from(bridge.as_obj()),
            "stopBleWakeAdvert",
            "(J)V",
            &[JValue::Long(self.id)],
        )
        .and_then(|value| value.v())
        .map_err(|e| {
            clear_pending_exception(&env);
            format!("stop Android BLE advertiser: {e}")
        })
    }
}

/// Opens an attached USB OTG device file descriptor via `UsbManager` for `owly-userspace`.
#[allow(dead_code)]
pub(crate) fn open_usb_device_fd(vendor_id: u16, product_id: u16) -> Result<i32, String> {
    let (env, bridge) = bridge_env()?;
    let fd = env
        .call_static_method(
            JClass::from(bridge.as_obj()),
            "openUsbDeviceFd",
            "(II)I",
            &[
                JValue::Int(i32::from(vendor_id)),
                JValue::Int(i32::from(product_id)),
            ],
        )
        .and_then(|value| value.i())
        .map_err(|e| {
            clear_pending_exception(&env);
            format!("open Android USB OTG fd: {e}")
        })?;
    if fd < 0 {
        return Err(take_string_error(
            &env,
            bridge,
            "takeUsbError",
            "Android USB OTG open failed without an error message",
        ));
    }
    Ok(fd)
}

/// Releases the `UsbDeviceConnection` backing `fd` after `owly-userspace` finishes.
#[allow(dead_code)]
pub(crate) fn close_usb_device_fd(fd: i32) {
    if fd < 0 {
        return;
    }
    let Ok((env, bridge)) = bridge_env() else {
        return;
    };
    let res = env.call_static_method(
        JClass::from(bridge.as_obj()),
        "closeUsbDeviceFd",
        "(I)V",
        &[JValue::Int(fd)],
    );
    if res.is_err() {
        clear_pending_exception(&env);
    }
}

fn take_string_error(env: &JNIEnv<'_>, bridge: &GlobalRef, method: &str, fallback: &str) -> String {
    let result = env
        .call_static_method(
            JClass::from(bridge.as_obj()),
            method,
            "()Ljava/lang/String;",
            &[],
        )
        .and_then(|value| value.l());
    let Ok(message) = result else {
        clear_pending_exception(env);
        return fallback.to_string();
    };
    if message.is_null() {
        return fallback.to_string();
    }
    let text = env
        .get_string(JString::from(message))
        .map(Into::into)
        .unwrap_or_else(|e| {
            clear_pending_exception(env);
            format!("read Android bridge error: {e}")
        });
    let _ = env.delete_local_ref(message);
    text
}
