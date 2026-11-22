//! Android JNI entry points for initializing `btleplug`'s Java helper bridge.

use std::ffi::c_void;

use jni::objects::JClass;
use jni::sys::{jboolean, jint, JNI_FALSE, JNI_TRUE, JNI_VERSION_1_6};
use jni::{JNIEnv, JavaVM};

use crate::set_last_error;

/// Best-effort initialization when Android loads the library through
/// `System.loadLibrary("airdrop_cli")`.
#[no_mangle]
pub extern "system" fn JNI_OnLoad(vm: JavaVM, _reserved: *mut c_void) -> jint {
    if let Ok(env) = vm.get_env() {
        let _ = btleplug::platform::init(&env);
    }
    JNI_VERSION_1_6
}

/// Explicit initialization hook for `AirdropAndroidBridge.init()`.
#[no_mangle]
pub extern "system" fn Java_com_manymath_airdrop_AirdropAndroidBridge_nativeInit(
    env: JNIEnv,
    _class: JClass,
) -> jboolean {
    match btleplug::platform::init(&env) {
        Ok(()) => JNI_TRUE,
        Err(e) => {
            set_last_error(format!("btleplug android init: {e}"));
            JNI_FALSE
        }
    }
}
