//! Android JNI entry points for `btleplug` and BLE peripheral advertising.

use std::ffi::c_void;
use std::sync::OnceLock;

use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jint, jlong, JNI_FALSE, JNI_TRUE, JNI_VERSION_1_6};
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
/// helper classes. BLE advertising does not depend on this entry point.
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

/// Kotlin-owned Android BLE advertiser, referenced by an opaque numeric ID.
pub(crate) struct AndroidBleAdvertiser {
    id: jlong,
}

impl AndroidBleAdvertiser {
    pub(crate) fn start(payload: &[u8]) -> Result<Self, String> {
        let vm = JAVA_VM
            .get()
            .ok_or_else(|| "AirdropAndroidBridge.init(context) must be called first".to_string())?;
        let bridge = BRIDGE_CLASS
            .get()
            .ok_or_else(|| "AirdropAndroidBridge.init(context) must be called first".to_string())?;
        let env = vm
            .attach_current_thread()
            .map_err(|e| format!("attach Android JNI thread: {e}"))?;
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
            return Err(take_bridge_error(&env, bridge));
        }
        Ok(Self { id })
    }

    pub(crate) fn stop(self) -> Result<(), String> {
        let vm = JAVA_VM
            .get()
            .ok_or_else(|| "Android JavaVM is unavailable".to_string())?;
        let bridge = BRIDGE_CLASS
            .get()
            .ok_or_else(|| "Android bridge class is unavailable".to_string())?;
        let env = vm
            .attach_current_thread()
            .map_err(|e| format!("attach Android JNI thread: {e}"))?;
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

fn take_bridge_error(env: &JNIEnv<'_>, bridge: &GlobalRef) -> String {
    let result = env
        .call_static_method(
            JClass::from(bridge.as_obj()),
            "takeBleWakeAdvertError",
            "()Ljava/lang/String;",
            &[],
        )
        .and_then(|value| value.l());
    let Ok(message) = result else {
        clear_pending_exception(env);
        return "Android BLE advertiser failed without an error message".to_string();
    };
    if message.is_null() {
        return "Android BLE advertiser failed without an error message".to_string();
    }
    env.get_string(JString::from(message))
        .map(Into::into)
        .unwrap_or_else(|e| {
            clear_pending_exception(env);
            format!("read Android BLE advertiser error: {e}")
        })
}
