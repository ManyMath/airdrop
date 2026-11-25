//! Cross-platform Apple AirDrop v3 BLE wake advertisement (`0x004C`, `0x05`).
//!
//! - Linux: BlueZ `org.bluez.LEAdvertisingManager1` over system D-Bus (`dbus-tokio`),
//!   advertising `Type = "peripheral"` (connectable) with 100 ms intervals (`BLE-5`).
//! - Windows: WinRT `BluetoothLEAdvertisementPublisher` (`windows`), broadcasting
//!   manufacturer data `0x004C` (`ADV_NONCONN_IND`, non-connectable per WinRT limits).
//! - Android: delegates to the host-bundled `AirdropAndroidBridge`, using
//!   `BluetoothLeAdvertiser` in connectable low-latency legacy mode.
//! - macOS / other targets: returns a clear error (macOS should use Bonjour P2P/AWDL
//!   or CoreBluetooth peripheral manager in app bundles).

use std::panic::{catch_unwind, AssertUnwindSafe};

use owly_airdrop::proto::ble::Advert;

use crate::set_last_error;

#[cfg(any(target_os = "linux", windows))]
const APPLE_COMPANY_ID: u16 = 0x004C;

/// Builds the 20-byte AirDrop v3 Continuity TLV (`0x05`) payload (without company ID).
pub(crate) unsafe fn build_v3_payload_from_ptrs(
    tag_ptr: *const u8,
    hashes_ptr: *const u8,
    hash_count: u32,
) -> Vec<u8> {
    let mut tag = [0u8; 3];
    if !tag_ptr.is_null() {
        tag.copy_from_slice(std::slice::from_raw_parts(tag_ptr, 3));
    }
    let mut hashes = [[0u8; 2]; 4];
    let count = (hash_count as usize).min(4);
    if !hashes_ptr.is_null() && count > 0 {
        let raw = std::slice::from_raw_parts(hashes_ptr, count * 2);
        let (pairs, remainder) = raw.as_chunks::<2>();
        debug_assert!(remainder.is_empty());
        for (slot, chunk) in hashes.iter_mut().zip(pairs) {
            slot.copy_from_slice(chunk);
        }
    }
    Advert {
        tag,
        apple_id: hashes[0],
        phone: hashes[1],
        email: hashes[2],
        email2: hashes[3],
    }
    .manufacturer_data()
}

/// Opaque handle to a running AirDrop BLE wake advertisement.
pub struct AirdropBleAdvertiserHandle {
    #[cfg(target_os = "linux")]
    inner: linux::LinuxAdvertiser,
    #[cfg(windows)]
    inner: win::WinAdvertiser,
    #[cfg(target_os = "android")]
    inner: crate::android_jni::AndroidBleAdvertiser,
    #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
    _unused: (),
}

impl AirdropBleAdvertiserHandle {
    fn start(payload: Vec<u8>) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        {
            Ok(Self {
                inner: linux::LinuxAdvertiser::start(payload)?,
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                inner: win::WinAdvertiser::start(&payload)?,
            })
        }
        #[cfg(target_os = "android")]
        {
            Ok(Self {
                inner: crate::android_jni::AndroidBleAdvertiser::start(&payload)?,
            })
        }
        #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
        {
            let _ = payload;
            Err(
                "BLE wake advertising is only supported on Android, Linux (BlueZ), and Windows (WinRT)"
                    .to_string(),
            )
        }
    }

    pub(crate) fn stop(self) {
        #[cfg(target_os = "linux")]
        self.inner.stop();
        #[cfg(windows)]
        self.inner.stop();
        #[cfg(target_os = "android")]
        if let Err(e) = self.inner.stop() {
            set_last_error(e);
        }
    }
}

/// Best-effort ephemeral AirDrop v3 BLE wake broadcast (`BLE-1`) used during
/// `browseP2p`. Returns `None` if unsupported or the BLE stack cannot advertise.
#[cfg(any(target_os = "linux", windows))]
pub(crate) fn try_start_ephemeral_wake() -> Option<AirdropBleAdvertiserHandle> {
    let mut tag = [0u8; 3];
    if getrandom::fill(&mut tag).is_err() {
        return None;
    }
    let payload = Advert::anonymous(tag).manufacturer_data();
    AirdropBleAdvertiserHandle::start(payload).ok()
}

/// Starts broadcasting an Apple AirDrop v3 BLE wake advertisement (`0x004C`).
///
/// Returns `null` on failure (`airdrop_last_error()` holds the reason).
///
/// # Safety
///
/// - If `tag_ptr` is non-null, it must be valid for reads of 3 bytes.
/// - If `hashes_ptr` is non-null and `hash_count > 0`, it must be valid for
///   reads of `min(hash_count, 4) * 2` bytes.
#[no_mangle]
pub unsafe extern "C" fn airdrop_ble_advertiser_start(
    tag_ptr: *const u8,
    hashes_ptr: *const u8,
    hash_count: u32,
) -> *mut AirdropBleAdvertiserHandle {
    let res = catch_unwind(AssertUnwindSafe(
        || -> Result<AirdropBleAdvertiserHandle, String> {
            let payload = build_v3_payload_from_ptrs(tag_ptr, hashes_ptr, hash_count);
            AirdropBleAdvertiserHandle::start(payload)
        },
    ));

    match res {
        Ok(Ok(handle)) => Box::into_raw(Box::new(handle)),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_ble_advertiser_start");
            std::ptr::null_mut()
        }
    }
}

/// Stops and frees a running [`AirdropBleAdvertiserHandle`].
///
/// # Safety
///
/// `handle` must be null or a pointer previously returned by
/// `airdrop_ble_advertiser_start` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn airdrop_ble_advertiser_stop(handle: *mut AirdropBleAdvertiserHandle) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let handle = Box::from_raw(handle);
        handle.stop();
    }));
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::ffi::CString;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use dbus::arg::{PropMap, RefArg, Variant};
    use dbus::channel::{MatchingReceiver, Sender, Token};
    use dbus::message::MatchRule;
    use dbus::nonblock::stdintf::org_freedesktop_dbus::{ObjectManager, Properties};
    use dbus::nonblock::{Proxy, SyncConnection};
    use dbus::strings::{ErrorName, Path};
    use dbus::MessageType;
    use dbus_tokio::connection;
    use owly_airdrop::proto::ble::INTERVAL_MS;
    use tokio::task::JoinHandle;

    use super::APPLE_COMPANY_ID;
    use crate::transfer::shared_rt;

    const LE_ADV_IFACE: &str = "org.bluez.LEAdvertisement1";
    const LE_MGR_IFACE: &str = "org.bluez.LEAdvertisingManager1";
    const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
    const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
    const INTROSPECT_IFACE: &str = "org.freedesktop.DBus.Introspectable";
    const INTROSPECT_XML: &str = r#"<node>
  <interface name="org.bluez.LEAdvertisement1">
    <method name="Release"/>
    <property name="Type" type="s" access="read"/>
    <property name="MinInterval" type="u" access="read"/>
    <property name="MaxInterval" type="u" access="read"/>
    <property name="ManufacturerData" type="a{qv}" access="read"/>
  </interface>
</node>"#;

    static NEXT_SEQ: AtomicU32 = AtomicU32::new(1);

    pub(super) struct LinuxAdvertiser {
        conn: Arc<SyncConnection>,
        adapter: Path<'static>,
        adv_path: Path<'static>,
        token: Token,
        powered_on: bool,
        resource_task: JoinHandle<()>,
    }

    impl LinuxAdvertiser {
        pub(super) fn start(payload: Vec<u8>) -> Result<Self, String> {
            let rt = shared_rt()?;
            rt.block_on(async move {
                let (resource, conn) = connection::new_system_sync()
                    .map_err(|e| format!("D-Bus system bus connect: {e}"))?;
                let resource_task = tokio::spawn(async move {
                    let _ = resource.await;
                });

                let root = Proxy::new("org.bluez", "/", Duration::from_secs(5), conn.clone());
                let objects = root.get_managed_objects().await.map_err(|e| {
                    resource_task.abort();
                    format!("BlueZ GetManagedObjects: {e}")
                })?;
                let mut adapters: Vec<Path<'static>> = objects
                    .into_iter()
                    .filter(|(_, ifaces)| ifaces.contains_key(LE_MGR_IFACE))
                    .map(|(path, _)| path)
                    .collect();
                adapters.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
                let Some(adapter) = adapters.into_iter().next() else {
                    resource_task.abort();
                    return Err("no BlueZ adapter supporting LEAdvertisingManager1".to_string());
                };

                let seq = NEXT_SEQ.fetch_add(1, Ordering::Relaxed);
                let adv_path: Path<'static> =
                    format!("/com/manymath/airdrop/advert_{}_{seq}", std::process::id()).into();

                let mut rule = MatchRule::new();
                rule.msg_type = Some(MessageType::MethodCall);
                rule.path = Some(adv_path.clone());

                let payload_arc = Arc::new(payload);
                let token = conn.start_receive(
                    rule,
                    Box::new(move |msg, c| {
                        let reply = handle_method_call(&msg, &payload_arc);
                        let _ = c.send(reply);
                        true
                    }),
                );

                let adapter_proxy = Proxy::new(
                    "org.bluez",
                    adapter.clone(),
                    Duration::from_secs(5),
                    conn.clone(),
                );

                let mut powered_on = false;
                let already_powered: bool = adapter_proxy
                    .get(ADAPTER_IFACE, "Powered")
                    .await
                    .unwrap_or(true);
                if !already_powered {
                    if let Err(e) = adapter_proxy.set(ADAPTER_IFACE, "Powered", true).await {
                        conn.stop_receive(token);
                        resource_task.abort();
                        return Err(format!("BlueZ adapter power on: {e}"));
                    }
                    powered_on = true;
                }

                let options: PropMap = HashMap::new();
                let reg_res: Result<(), dbus::Error> = adapter_proxy
                    .method_call(LE_MGR_IFACE, "RegisterAdvertisement", (&adv_path, options))
                    .await;
                if let Err(e) = reg_res {
                    if powered_on {
                        let _ = adapter_proxy.set(ADAPTER_IFACE, "Powered", false).await;
                    }
                    conn.stop_receive(token);
                    resource_task.abort();
                    return Err(format!("BlueZ RegisterAdvertisement: {e}"));
                }

                Ok(Self {
                    conn,
                    adapter,
                    adv_path,
                    token,
                    powered_on,
                    resource_task,
                })
            })
        }

        pub(super) fn stop(self) {
            if let Ok(rt) = shared_rt() {
                rt.block_on(async move {
                    let proxy = Proxy::new(
                        "org.bluez",
                        self.adapter.clone(),
                        Duration::from_secs(3),
                        self.conn.clone(),
                    );
                    let _: Result<(), dbus::Error> = proxy
                        .method_call(LE_MGR_IFACE, "UnregisterAdvertisement", (&self.adv_path,))
                        .await;
                    if self.powered_on {
                        let _ = proxy.set(ADAPTER_IFACE, "Powered", false).await;
                    }
                    self.conn.stop_receive(self.token);
                    self.resource_task.abort();
                });
            } else {
                self.conn.stop_receive(self.token);
                self.resource_task.abort();
            }
        }
    }

    fn build_props(payload: &[u8]) -> PropMap {
        let mut props: PropMap = HashMap::new();
        props.insert(
            "Type".to_string(),
            Variant(Box::new(String::from("peripheral")) as Box<dyn RefArg>),
        );
        props.insert(
            "MinInterval".to_string(),
            Variant(Box::new(INTERVAL_MS) as Box<dyn RefArg>),
        );
        props.insert(
            "MaxInterval".to_string(),
            Variant(Box::new(INTERVAL_MS) as Box<dyn RefArg>),
        );
        let mut mfr: HashMap<u16, Variant<Vec<u8>>> = HashMap::new();
        mfr.insert(APPLE_COMPANY_ID, Variant(payload.to_vec()));
        props.insert(
            "ManufacturerData".to_string(),
            Variant(Box::new(mfr) as Box<dyn RefArg>),
        );
        props
    }

    fn dbus_err(msg: &dbus::Message, name: &str, text: &str) -> dbus::Message {
        let err_name = ErrorName::from(name);
        let c_text = CString::new(text).unwrap_or_default();
        msg.error(&err_name, &c_text)
    }

    fn handle_method_call(msg: &dbus::Message, payload: &[u8]) -> dbus::Message {
        let iface = msg.interface().map(|i| i.to_string());
        let member = msg.member().map(|m| m.to_string());

        match (iface.as_deref(), member.as_deref()) {
            (Some(INTROSPECT_IFACE), Some("Introspect")) => {
                msg.method_return().append1(INTROSPECT_XML)
            }
            (Some(LE_ADV_IFACE), Some("Release")) => msg.method_return(),
            (Some(PROPS_IFACE), Some("GetAll")) => {
                let target_iface: Result<String, _> = msg.read1();
                match target_iface {
                    Ok(i) if i == LE_ADV_IFACE => msg.method_return().append1(build_props(payload)),
                    Ok(i) => dbus_err(
                        msg,
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        &format!("unknown interface {i}"),
                    ),
                    Err(e) => dbus_err(
                        msg,
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        &format!("bad GetAll args: {e}"),
                    ),
                }
            }
            (Some(PROPS_IFACE), Some("Get")) => {
                let (target_iface, prop_name): (Result<String, _>, Result<String, _>) = {
                    let mut iter = msg.iter_init();
                    (iter.read(), iter.read())
                };
                match (target_iface, prop_name) {
                    (Ok(i), Ok(p)) if i == LE_ADV_IFACE => match p.as_str() {
                        "Type" => msg.method_return().append1(Variant("peripheral")),
                        "MinInterval" | "MaxInterval" => {
                            msg.method_return().append1(Variant(INTERVAL_MS))
                        }
                        "ManufacturerData" => {
                            let mut mfr: HashMap<u16, Variant<Vec<u8>>> = HashMap::new();
                            mfr.insert(APPLE_COMPANY_ID, Variant(payload.to_vec()));
                            msg.method_return().append1(Variant(mfr))
                        }
                        _ => dbus_err(
                            msg,
                            "org.freedesktop.DBus.Error.UnknownProperty",
                            &format!("unknown property {p}"),
                        ),
                    },
                    (Ok(i), Ok(_)) => dbus_err(
                        msg,
                        "org.freedesktop.DBus.Error.UnknownProperty",
                        &format!("unknown interface {i}"),
                    ),
                    (Err(e), _) | (_, Err(e)) => dbus_err(
                        msg,
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        &format!("bad Get args: {e}"),
                    ),
                }
            }
            _ => dbus_err(
                msg,
                "org.freedesktop.DBus.Error.UnknownMethod",
                "method not implemented",
            ),
        }
    }
}

#[cfg(windows)]
mod win {
    use windows::Devices::Bluetooth::Advertisement::{
        BluetoothLEAdvertisementPublisher, BluetoothLEManufacturerData,
    };
    use windows::Storage::Streams::DataWriter;

    use super::APPLE_COMPANY_ID;

    pub(super) struct WinAdvertiser {
        publisher: BluetoothLEAdvertisementPublisher,
    }

    impl WinAdvertiser {
        pub(super) fn start(payload: &[u8]) -> Result<Self, String> {
            let publisher = BluetoothLEAdvertisementPublisher::new()
                .map_err(|e| format!("WinRT BluetoothLEAdvertisementPublisher::new: {e}"))?;
            let writer = DataWriter::new().map_err(|e| format!("WinRT DataWriter::new: {e}"))?;
            writer
                .WriteBytes(payload)
                .map_err(|e| format!("WinRT WriteBytes: {e}"))?;
            let buffer = writer
                .DetachBuffer()
                .map_err(|e| format!("WinRT DetachBuffer: {e}"))?;

            let mfr = BluetoothLEManufacturerData::new()
                .map_err(|e| format!("WinRT BluetoothLEManufacturerData::new: {e}"))?;
            mfr.SetCompanyId(APPLE_COMPANY_ID)
                .map_err(|e| format!("WinRT SetCompanyId: {e}"))?;
            mfr.SetData(&buffer)
                .map_err(|e| format!("WinRT SetData: {e}"))?;

            let advert = publisher
                .Advertisement()
                .map_err(|e| format!("WinRT Advertisement: {e}"))?;
            let mfr_list = advert
                .ManufacturerData()
                .map_err(|e| format!("WinRT ManufacturerData: {e}"))?;
            mfr_list
                .Append(&mfr)
                .map_err(|e| format!("WinRT ManufacturerData.Append: {e}"))?;

            publisher
                .Start()
                .map_err(|e| format!("WinRT BluetoothLEAdvertisementPublisher::Start: {e}"))?;
            Ok(Self { publisher })
        }

        pub(super) fn stop(self) {
            let _ = self.publisher.Stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_payload_builder_builds_expected_wire_format() {
        let tag = [0x11u8, 0x22, 0x33];
        let hashes = [0xaa, 0xbb, 0xcc, 0xdd];
        let bytes = unsafe { build_v3_payload_from_ptrs(tag.as_ptr(), hashes.as_ptr(), 2) };
        assert_eq!(bytes.len(), 20);
        assert_eq!(bytes[0..3], [0x05, 0x12, 0x40]);
        assert_eq!(bytes[3..6], tag);
        assert_eq!(bytes[10], 0x03);
        assert_eq!(bytes[11..15], hashes);
    }

    #[test]
    fn stop_null_advertiser_is_safe() {
        unsafe { airdrop_ble_advertiser_stop(std::ptr::null_mut()) };
    }
}
