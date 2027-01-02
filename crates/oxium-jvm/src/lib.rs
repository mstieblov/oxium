//! Zero-logic JNI bindings for the Oxium Java and Kotlin JVM SDKs.
//!
//! All selector matching, quiescence verification, socket multiplexing, MITM TLS
//! interception, WireMock stub evaluation, and causal recording live strictly inside
//! `oxium-core`, `oxium-netmock`, `oxium-protocol`, and `oxium-recorder`.
//!
//! This crate only marshals JNI primitives/strings, runs async `oxium-core` futures
//! on a dedicated Tokio runtime, and maps `OxiumError` to typed JVM exceptions
//! without panicking across the FFI boundary.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use jni::errors::Error as JniError;
use jni::objects::{JByteArray, JClass, JObject, JObjectArray, JString};
use jni::strings::{JNIStr, JNIString};
use jni::sys::{jboolean, jdouble, jfloat, jint, jlong, jshort, jstring};
use jni::{Env, EnvUnowned, Outcome, jni_str};
use oxium_core::{OxiumConfig, OxiumSession, TargetDevice};
use oxium_netmock::{NetworkConditions, NetworkMode, WireMockMapping, WsServerCommand};
use oxium_protocol::{
    AccessibilityEventFilter, AtomicAction, DeviceOrientation, FocusKind, FrameStatsRequest,
    GlobalActionKind, NetworkExpectation, PlatformKind, RotationCommand, Selector,
    ServiceConfigRequest,
};
use oxium_recorder::CausalRecorder;
use tokio::runtime::{Builder as RuntimeBuilder, Runtime};

const EXC_RUNTIME: &JNIStr = jni_str!("io/oxium/OxiumException");
const EXC_ASSERTION: &JNIStr = jni_str!("io/oxium/OxiumAssertionError");
const EXC_ILLEGAL_ARG: &JNIStr = jni_str!("java/lang/IllegalArgumentException");

struct JvmSession {
    rt: Arc<Runtime>,
    inner: Arc<OxiumSession>,
}

enum JvmErr {
    Arg(String),
    Assertion(String),
    Runtime(String),
}

impl JvmErr {
    fn class_name(&self) -> &'static JNIStr {
        match self {
            Self::Arg(_) => EXC_ILLEGAL_ARG,
            Self::Assertion(_) => EXC_ASSERTION,
            Self::Runtime(_) => EXC_RUNTIME,
        }
    }

    fn message(&self) -> &str {
        match self {
            Self::Arg(m) | Self::Assertion(m) | Self::Runtime(m) => m,
        }
    }
}

static NEXT_SESSION_ID: AtomicI64 = AtomicI64::new(1);
static SESSIONS: LazyLock<Mutex<HashMap<jlong, Arc<JvmSession>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn insert_session(session: JvmSession) -> Result<jlong, JvmErr> {
    let id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let mut map = SESSIONS
        .lock()
        .map_err(|_| JvmErr::Runtime("session registry poisoned".to_owned()))?;
    map.insert(id, Arc::new(session));
    Ok(id)
}

fn get_session(handle: jlong) -> Result<Arc<JvmSession>, JvmErr> {
    if handle <= 0 {
        return Err(JvmErr::Runtime("Oxium session is closed".to_owned()));
    }
    let map = SESSIONS
        .lock()
        .map_err(|_| JvmErr::Runtime("session registry poisoned".to_owned()))?;
    map.get(&handle)
        .cloned()
        .ok_or_else(|| JvmErr::Runtime("Oxium session is closed".to_owned()))
}

fn remove_session(handle: jlong) {
    if handle > 0
        && let Ok(mut map) = SESSIONS.lock()
    {
        map.remove(&handle);
    }
}

impl From<JniError> for JvmErr {
    fn from(e: JniError) -> Self {
        Self::Runtime(e.to_string())
    }
}

fn throw_err(env: &mut Env<'_>, err: JvmErr) {
    if !env.exception_check() {
        let msg = JNIString::from(err.message());
        let _ = env.throw_new(err.class_name(), &msg);
    }
}

fn throw_unowned(env: &mut EnvUnowned<'_>, err: JvmErr) {
    let _ = env
        .with_env(|e| -> Result<(), JvmErr> {
            throw_err(e, err);
            Ok(())
        })
        .into_outcome();
}

fn opt_string(env: &mut Env<'_>, value: &JString<'_>) -> Result<Option<String>, JvmErr> {
    if value.is_null() {
        return Ok(None);
    }
    value
        .try_to_string(env)
        .map(Some)
        .map_err(|e| JvmErr::Arg(format!("invalid JNI string: {e}")))
}

fn req_string(env: &mut Env<'_>, value: &JString<'_>, name: &str) -> Result<String, JvmErr> {
    opt_string(env, value)?
        .ok_or_else(|| JvmErr::Arg(format!("argument '{name}' must not be null")))
}

fn new_jstring(env: &mut EnvUnowned<'_>, s: &str) -> jstring {
    match env
        .with_env(|e| -> Result<jstring, JvmErr> {
            e.new_string(s)
                .map(|js| js.into_raw())
                .map_err(|err| JvmErr::Runtime(format!("failed to allocate JNI string: {err}")))
        })
        .into_outcome()
    {
        Outcome::Ok(ptr) => ptr,
        Outcome::Err(e) => {
            throw_unowned(env, e);
            std::ptr::null_mut()
        }
        Outcome::Panic(_) => {
            throw_unowned(env, JvmErr::Runtime("internal panic allocating JNI string".to_owned()));
            std::ptr::null_mut()
        }
    }
}

fn new_opt_jstring(env: &mut EnvUnowned<'_>, s: Option<&str>) -> jstring {
    match s {
        Some(v) => new_jstring(env, v),
        None => std::ptr::null_mut(),
    }
}

fn new_string_array<'a>(env: &mut EnvUnowned<'a>, items: &[String]) -> JObjectArray<'a> {
    match env
        .with_env(|e| -> Result<JObjectArray<'a>, JvmErr> {
            let str_class = e
                .find_class(jni_str!("java/lang/String"))
                .map_err(|err| JvmErr::Runtime(format!("String class lookup failed: {err}")))?;
            let len_i32 = i32::try_from(items.len())
                .map_err(|_| JvmErr::Runtime("string array exceeds i32 length".to_owned()))?;
            let arr = e
                .new_object_array(len_i32, str_class, JObject::null())
                .map_err(|err| JvmErr::Runtime(format!("array alloc failed: {err}")))?;
            for (idx, item) in items.iter().enumerate() {
                let js = e
                    .new_string(item)
                    .map_err(|err| JvmErr::Runtime(format!("string alloc failed: {err}")))?;
                let res = arr.set_element(e, idx, &js);
                e.delete_local_ref(js);
                res.map_err(|err| JvmErr::Runtime(format!("array write failed: {err}")))?;
            }
            Ok(arr)
        })
        .into_outcome()
    {
        Outcome::Ok(arr) => arr,
        Outcome::Err(e) => {
            throw_unowned(env, e);
            JObjectArray::<JObject<'_>>::null()
        }
        Outcome::Panic(_) => {
            throw_unowned(env, JvmErr::Runtime("internal panic allocating JNI array".to_owned()));
            JObjectArray::<JObject<'_>>::null()
        }
    }
}

/// Looks up the `Arc<JvmSession>` for `handle` from the synchronized registry,
/// preventing use-after-free when `close()` races with in-flight native calls,
/// and catches Rust panics before crossing the `extern "system"` FFI boundary.
unsafe fn with_session<'a, R>(
    env: &mut EnvUnowned<'a>,
    handle: jlong,
    f: impl FnOnce(&mut Env<'a>, &JvmSession) -> Result<R, JvmErr>,
) -> Option<R> {
    let session = match get_session(handle) {
        Ok(s) => s,
        Err(e) => {
            throw_unowned(env, e);
            return None;
        }
    };
    match env.with_env(|e| f(e, &session)).into_outcome() {
        Outcome::Ok(v) => Some(v),
        Outcome::Err(e) => {
            throw_unowned(env, e);
            None
        }
        Outcome::Panic(_) => {
            throw_unowned(env, JvmErr::Runtime("internal panic caught at JNI boundary".to_owned()));
            None
        }
    }
}

fn parse_network_mode(mode: &str) -> Result<NetworkMode, JvmErr> {
    match mode {
        "passthrough" => Ok(NetworkMode::Passthrough),
        "hybrid" => Ok(NetworkMode::Hybrid),
        "hermetic" => Ok(NetworkMode::Hermetic),
        other => Err(JvmErr::Arg(format!(
            "invalid network mode '{other}' (expected 'passthrough', 'hybrid', or 'hermetic')"
        ))),
    }
}

fn parse_appearance(mode: &str) -> Result<bool, JvmErr> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "dark" => Ok(true),
        "light" => Ok(false),
        other => Err(JvmErr::Arg(format!(
            "invalid appearance '{other}' (expected 'dark' or 'light')"
        ))),
    }
}

fn parse_orientation(orientation: &str) -> Result<DeviceOrientation, JvmErr> {
    DeviceOrientation::from_name(orientation).ok_or_else(|| {
        JvmErr::Arg(format!(
            "invalid orientation '{orientation}' (expected 'portrait', 'landscape_left', 'portrait_upside_down', or 'landscape_right')"
        ))
    })
}

fn parse_global_action(action: &str) -> Result<GlobalActionKind, JvmErr> {
    GlobalActionKind::from_name(action)
        .ok_or_else(|| JvmErr::Arg(format!("unknown global action '{action}'")))
}

fn parse_focus_kind(kind: &str) -> Result<FocusKind, JvmErr> {
    FocusKind::from_name(kind).ok_or_else(|| {
        JvmErr::Arg(format!(
            "invalid focus kind '{kind}' (expected 'input' or 'accessibility')"
        ))
    })
}

fn parse_rotation(rotation: &str) -> Result<RotationCommand, JvmErr> {
    RotationCommand::from_name(rotation).ok_or_else(|| {
        JvmErr::Arg(format!(
            "invalid rotation '{rotation}' (expected 'freeze_0', 'freeze_90', 'freeze_180', 'freeze_270', or 'unfreeze')"
        ))
    })
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeConnect<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    target: JString<'local>,
    config_path: JString<'local>,
    serial_or_addr: JString<'local>,
    report_dir: JString<'local>,
) -> jlong {
    let res = env
        .with_env(|e| -> Result<jlong, JvmErr> {
            let target = opt_string(e, &target)?;
            let config_path = opt_string(e, &config_path)?;
            let serial_or_addr = opt_string(e, &serial_or_addr)?;
            let report_dir = opt_string(e, &report_dir)?;

            let cfg = OxiumConfig::load_or_env(config_path.as_deref(), report_dir.as_deref())
                .map_err(|err| JvmErr::Arg(err.to_string()))?;
            let target_dev =
                TargetDevice::resolve_or_env(target.as_deref(), serial_or_addr.as_deref())
                    .map_err(JvmErr::Arg)?;

            let rt = RuntimeBuilder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|err| JvmErr::Runtime(format!("tokio init failed: {err}")))?;

            let session = rt
                .block_on(OxiumSession::connect(cfg, target_dev))
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;

            insert_session(JvmSession {
                rt: Arc::new(rt),
                inner: Arc::new(session),
            })
        })
        .into_outcome();

    match res {
        Outcome::Ok(handle) => handle,
        Outcome::Err(e) => {
            throw_unowned(&mut env, e);
            0
        }
        Outcome::Panic(_) => {
            throw_unowned(&mut env, JvmErr::Runtime("internal panic caught in nativeConnect".to_owned()));
            0
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeClose(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    remove_session(handle);
}

// ---------------------------------------------------------------------------
// Device & Session Metadata
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeDeviceId<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe { with_session(&mut env, handle, |_e, s| Ok(s.inner.handshake().device_id.clone())) }
        .map(|s| new_jstring(&mut env, &s))
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativePlatform<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            Ok(match s.inner.handshake().platform {
                PlatformKind::Android => "android",
                PlatformKind::Ios => "ios",
                PlatformKind::VirtualLoopback => "virtual_loopback",
            })
        })
    }
    .map(|s| new_jstring(&mut env, s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeOsVersion<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe { with_session(&mut env, handle, |_e, s| Ok(s.inner.handshake().os_version.clone())) }
        .map(|s| new_jstring(&mut env, &s))
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeScreenWidth<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jint {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            Ok(jint::from(s.inner.handshake().screen_width))
        })
    }
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeScreenHeight<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jint {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            Ok(jint::from(s.inner.handshake().screen_height))
        })
    }
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeAgentVersion<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            Ok(s.inner.handshake().agent_version.clone())
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeProxyUrl<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe { with_session(&mut env, handle, |_e, s| Ok(s.inner.proxy().proxy_url())) }
        .map(|s| new_jstring(&mut env, &s))
        .unwrap_or(std::ptr::null_mut())
}

// ---------------------------------------------------------------------------
// Core Atomic Actions & Expectations
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeActJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    selector_json: JString<'local>,
    action_json: JString<'local>,
    timeout_ms: jlong,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let sel_str = req_string(e, &selector_json, "selectorJson")?;
            let act_str = req_string(e, &action_json, "actionJson")?;
            let selector: Selector = serde_json::from_str(&sel_str)
                .map_err(|err| JvmErr::Arg(format!("invalid selector json: {err}")))?;
            let action: AtomicAction = serde_json::from_str(&act_str)
                .map_err(|err| JvmErr::Arg(format!("invalid action json: {err}")))?;
            let timeout = if timeout_ms > 0 {
                Some(timeout_ms as u64)
            } else {
                None
            };
            let resp = s
                .rt
                .block_on(s.inner.act(selector, action, timeout))
                .map_err(|err| JvmErr::Assertion(err.to_string()))?;
            serde_json::to_string(&resp).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeExpectNetworkJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    expectation_json: JString<'local>,
    timeout_ms: jlong,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let exp_str = req_string(e, &expectation_json, "expectationJson")?;
            let expectation: NetworkExpectation = serde_json::from_str(&exp_str)
                .map_err(|err| JvmErr::Arg(format!("invalid network expectation json: {err}")))?;
            let timeout = if timeout_ms > 0 {
                Some(timeout_ms as u64)
            } else {
                None
            };
            s.rt.block_on(s.inner.expect_network(expectation, timeout))
                .map_err(|err| JvmErr::Assertion(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeScreenshot<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    save_path: JString<'local>,
) -> JByteArray<'local> {
    let bytes = unsafe {
        with_session(&mut env, handle, |e, s| {
            let save = opt_string(e, &save_path)?;
            let png = s
                .rt
                .block_on(s.inner.capture_screenshot())
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            if let Some(p) = save {
                let path = Path::new(&p);
                if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    fs::create_dir_all(parent)
                        .map_err(|err| JvmErr::Runtime(err.to_string()))?;
                }
                fs::write(path, &png).map_err(|err| JvmErr::Runtime(err.to_string()))?;
            }
            Ok(png)
        })
    };
    match bytes {
        Some(png) => match env
            .with_env(|e| -> Result<JByteArray<'local>, JvmErr> {
                e.byte_array_from_slice(&png)
                    .map_err(|err| JvmErr::Runtime(format!("byte array alloc failed: {err}")))
            })
            .into_outcome()
        {
            Outcome::Ok(arr) => arr,
            Outcome::Err(e) => {
                throw_unowned(&mut env, e);
                JByteArray::null()
            }
            Outcome::Panic(_) => {
                throw_unowned(&mut env, JvmErr::Runtime("internal panic allocating byte array".to_owned()));
                JByteArray::null()
            }
        },
        None => JByteArray::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeQueryElementJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    selector_json: JString<'local>,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let sel_str = req_string(e, &selector_json, "selectorJson")?;
            let selector: Selector = serde_json::from_str(&sel_str)
                .map_err(|err| JvmErr::Arg(format!("invalid selector json: {err}")))?;
            let info = s
                .rt
                .block_on(s.inner.query_element(&selector))
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            serde_json::to_string(&info).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

// ---------------------------------------------------------------------------
// Test Lifecycle & Reporting
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeBeginTest<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    test_name: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let name = req_string(e, &test_name, "testName")?;
            s.inner.begin_test(&name);
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeFinishTest<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    passed: jboolean,
    failure_message: JString<'local>,
) -> jstring {
    let out = unsafe {
        with_session(&mut env, handle, |e, s| {
            let msg = opt_string(e, &failure_message)?;
            let rec = s
                .rt
                .block_on(s.inner.finish_test(passed, msg))
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            match rec {
                Some(r) => serde_json::to_string(&r)
                    .map(Some)
                    .map_err(|err| JvmErr::Runtime(err.to_string())),
                None => Ok(None),
            }
        })
    };
    match out {
        Some(Some(s)) => new_opt_jstring(&mut env, Some(&s)),
        _ => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeFlushSuiteReports<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JObjectArray<'local> {
    let paths = unsafe {
        with_session(&mut env, handle, |_e, s| {
            let list = s
                .inner
                .flush_suite_reports()
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            Ok(list
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect::<Vec<_>>())
        })
    };
    match paths {
        Some(list) => new_string_array(&mut env, &list),
        None => JObjectArray::<JObject<'_>>::null(),
    }
}

// ---------------------------------------------------------------------------
// NetMock (WireMock + WebSockets + Network Conditions)
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeRegisterStubJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    mapping_json: JString<'local>,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let raw = req_string(e, &mapping_json, "mappingJson")?;
            let mapping: WireMockMapping = serde_json::from_str(&raw)
                .map_err(|err| JvmErr::Arg(format!("invalid wiremock mapping json: {err}")))?;
            s.inner
                .store()
                .register_dynamic_stub(mapping)
                .map_err(|err| JvmErr::Arg(err.to_string()))
        })
    }
    .map(|id| new_jstring(&mut env, &id))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeLoadWiremockDir<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    dir_path: JString<'local>,
) -> jint {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let dir = req_string(e, &dir_path, "dirPath")?;
            let count = s
                .inner
                .store()
                .load_wiremock_dir(&dir)
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            Ok(count as jint)
        })
    }
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeStubCallCount<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    stub_id: JString<'local>,
) -> jlong {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let id = req_string(e, &stub_id, "stubId")?;
            Ok(s.inner.store().stub_call_count(&id) as jlong)
        })
    }
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeCapturedExchangesJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            let list = s.inner.store().captured_exchanges();
            serde_json::to_string(&list).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeRegisterWsChannel<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    url_path: JString<'local>,
    host: JString<'local>,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let path = req_string(e, &url_path, "urlPath")?;
            let h = opt_string(e, &host)?;
            let ch = s.inner.store().ws_hub().register_channel(path, h, true);
            Ok(ch.id.clone())
        })
    }
    .map(|id| new_jstring(&mut env, &id))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeWsPushText<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    channel_id: JString<'local>,
    text: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let cid = req_string(e, &channel_id, "channelId")?;
            let payload = req_string(e, &text, "text")?;
            let ch = s
                .inner
                .store()
                .ws_hub()
                .get_channel(&cid)
                .ok_or_else(|| JvmErr::Arg(format!("unknown WebSocket channel '{cid}'")))?;
            ch.push_command(WsServerCommand::Text(payload));
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeWsAddAutoReply<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    channel_id: JString<'local>,
    match_substring: JString<'local>,
    reply_payload: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let cid = req_string(e, &channel_id, "channelId")?;
            let sub = req_string(e, &match_substring, "matchSubstring")?;
            let reply = req_string(e, &reply_payload, "replyPayload")?;
            let ch = s
                .inner
                .store()
                .ws_hub()
                .get_channel(&cid)
                .ok_or_else(|| JvmErr::Arg(format!("unknown WebSocket channel '{cid}'")))?;
            ch.add_auto_reply(sub, reply);
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeWsClose<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    channel_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let cid = req_string(e, &channel_id, "channelId")?;
            let ch = s
                .inner
                .store()
                .ws_hub()
                .get_channel(&cid)
                .ok_or_else(|| JvmErr::Arg(format!("unknown WebSocket channel '{cid}'")))?;
            ch.push_command(WsServerCommand::Close);
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeCapturedWsFramesJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            let frames = s.inner.store().ws_hub().captured_frames();
            serde_json::to_string(&frames).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetNetworkMode<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    mode: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let m = req_string(e, &mode, "mode")?;
            s.inner.store().set_mode(parse_network_mode(&m)?);
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetNetworkConditions(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    offline: jboolean,
    latency_ms: jlong,
    download_kbps: jint,
    upload_kbps: jint,
    packet_loss_percent: jint,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            let dl = if download_kbps > 0 {
                Some(download_kbps as u32)
            } else {
                None
            };
            let ul = if upload_kbps > 0 {
                Some(upload_kbps as u32)
            } else {
                None
            };
            let loss = packet_loss_percent.clamp(0, 100) as u8;
            s.inner.set_network_conditions(NetworkConditions {
                offline: offline,
                latency_ms: latency_ms.max(0) as u64,
                download_kbps: dl,
                upload_kbps: ul,
                packet_loss_percent: loss,
            });
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeClearNetworkConditions(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.inner.clear_network_conditions();
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeResetTestScope(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.inner.store().reset_test_scope();
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeAddPassthroughHost<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    host_pattern: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let pattern = req_string(e, &host_pattern, "hostPattern")?;
            s.inner.store().add_passthrough_host(pattern);
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeAddIdleIgnoreUrl<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    pattern: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let p = req_string(e, &pattern, "pattern")?;
            s.inner.store().add_idle_ignore_url(p);
            Ok(())
        });
    }
}

// ---------------------------------------------------------------------------
// Device Controls
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetAppearance<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    mode: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let m = req_string(e, &mode, "mode")?;
            let dark = parse_appearance(&m)?;
            s.rt.block_on(s.inner.set_appearance(dark))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetFontScale(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    scale: jfloat,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.set_font_scale(scale))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetLocale<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    locale: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let l = req_string(e, &locale, "locale")?;
            s.rt.block_on(s.inner.set_locale(&l))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetTimezone<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    tz: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let t = req_string(e, &tz, "tz")?;
            s.rt.block_on(s.inner.set_timezone(&t))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetLocation(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    lat: jdouble,
    lon: jdouble,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.set_location(lat, lon))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeClearLocation(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.clear_location())
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSendPushNotification<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    payload_json: JString<'local>,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let payload = req_string(e, &payload_json, "payloadJson")?;
            let app = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.send_push_notification(&payload, app.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeOpenNotifications(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.open_notifications())
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeLockDevice(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.lock_device())
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeUnlockDevice(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.unlock_device())
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetBattery(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    level: jint,
    charging: jboolean,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(
                s.inner
                    .set_battery(level.clamp(0, 100) as u8, charging),
            )
            .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetConnectivity(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    wifi: jint,
    cellular: jint,
    airplane: jint,
) {
    // Convention: -1 = unchanged (None), 0 = false, 1 = true
    let to_opt = |v: jint| -> Option<bool> {
        match v {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    };
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(
                s.inner
                    .set_connectivity(to_opt(wifi), to_opt(cellular), to_opt(airplane)),
            )
            .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetBiometricEnrolled(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    enrolled: jboolean,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.set_biometric_enrolled(enrolled))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeBiometricMatch(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    success: jboolean,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.biometric_match(success))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetClipboard<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    text: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let t = req_string(e, &text, "text")?;
            s.rt.block_on(s.inner.set_clipboard(&t))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeGetClipboard<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.get_clipboard())
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|t| new_jstring(&mut env, &t))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeIsKeyboardVisible(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jboolean {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.is_keyboard_visible())
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeHideKeyboard(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.hide_keyboard())
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeListContexts<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JObjectArray<'local> {
    let list = unsafe {
        with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.list_contexts())
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    };
    match list {
        Some(items) => new_string_array(&mut env, &items),
        None => JObjectArray::<JObject<'_>>::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSwitchContext<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    context: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let ctx = req_string(e, &context, "context")?;
            s.rt.block_on(s.inner.switch_context(&ctx))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeCompareScreenshotBaseline<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    baseline_path: JString<'local>,
    max_diff_ratio: jdouble,
) -> jdouble {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let p = req_string(e, &baseline_path, "baselinePath")?;
            s.rt.block_on(s.inner.compare_screenshot_baseline(Path::new(&p), max_diff_ratio))
                .map_err(|err| JvmErr::Assertion(err.to_string()))
        })
    }
    .unwrap_or(1.0)
}

// ---------------------------------------------------------------------------
// App Lifecycle, Permissions, Orientation, Files & Media
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeInstallApp<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    app_path: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let p = req_string(e, &app_path, "appPath")?;
            s.rt.block_on(s.inner.install_app(Path::new(&p)))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeLaunchApp<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let id = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.launch_app(id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeTerminateApp<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let id = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.terminate_app(id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeClearAppState<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let id = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.clear_app_state(id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeOpenDeepLink<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    url: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let u = req_string(e, &url, "url")?;
            s.rt.block_on(s.inner.open_deep_link(&u))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeGrantPermission<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    permission: JString<'local>,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let perm = req_string(e, &permission, "permission")?;
            let id = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.grant_permission(&perm, id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeRevokePermission<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    permission: JString<'local>,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let perm = req_string(e, &permission, "permission")?;
            let id = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.revoke_permission(&perm, id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeResetPermissions<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    app_id: JString<'local>,
    service: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let id = opt_string(e, &app_id)?;
            let svc = opt_string(e, &service)?;
            s.rt.block_on(s.inner.reset_permissions(id.as_deref(), svc.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetOrientation<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    orientation: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let o = req_string(e, &orientation, "orientation")?;
            let parsed = parse_orientation(&o)?;
            s.rt.block_on(s.inner.set_orientation(parsed))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeGetOrientation<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            let o = s
                .rt
                .block_on(s.inner.get_orientation())
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            Ok(o.as_snake_case())
        })
    }
    .map(|s| new_jstring(&mut env, s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativePushFile<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    local_path: JString<'local>,
    remote_path: JString<'local>,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let lp = req_string(e, &local_path, "localPath")?;
            let rp = req_string(e, &remote_path, "remotePath")?;
            let id = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.push_file(Path::new(&lp), &rp, id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativePullFile<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    remote_path: JString<'local>,
    local_path: JString<'local>,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let rp = req_string(e, &remote_path, "remotePath")?;
            let lp = req_string(e, &local_path, "localPath")?;
            let id = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.pull_file(&rp, Path::new(&lp), id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeAddMedia<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    local_path: JString<'local>,
    remote_dir: JString<'local>,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let lp = req_string(e, &local_path, "localPath")?;
            let rd = opt_string(e, &remote_dir)?;
            s.rt.block_on(s.inner.add_media(Path::new(&lp), rd.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSendToBackground<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    duration_ms: jlong,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let id = opt_string(e, &app_id)?;
            let dur = if duration_ms >= 0 {
                Some(duration_ms as u64)
            } else {
                None
            };
            s.rt.block_on(s.inner.send_to_background(dur, id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeActivateApp<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let id = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.activate_app(id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeUninstallApp<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let id = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.uninstall_app(id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeIsAppInstalled<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    app_id: JString<'local>,
) -> jboolean {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let id = opt_string(e, &app_id)?;
            s.rt.block_on(s.inner.is_app_installed(id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeGetAppState<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    app_id: JString<'local>,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let id = opt_string(e, &app_id)?;
            let state = s
                .rt
                .block_on(s.inner.get_app_state(id.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            Ok(state.as_snake_case())
        })
    }
    .map(|s| new_jstring(&mut env, s))
    .unwrap_or(std::ptr::null_mut())
}

// ---------------------------------------------------------------------------
// UiAutomation Parity & Recording
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativePerformGlobalAction<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    action: JString<'local>,
) -> jboolean {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let a = req_string(e, &action, "action")?;
            let parsed = parse_global_action(&a)?;
            s.rt.block_on(s.inner.perform_global_action(parsed))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeClearCache(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jboolean {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.clear_cache())
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeFindFocusJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    kind: JString<'local>,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let k = req_string(e, &kind, "kind")?;
            let parsed = parse_focus_kind(&k)?;
            let resp = s
                .rt
                .block_on(s.inner.find_focus(parsed))
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            serde_json::to_string(&resp).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetServiceConfigJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    config_json: JString<'local>,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let raw = req_string(e, &config_json, "configJson")?;
            let req: ServiceConfigRequest = serde_json::from_str(&raw)
                .map_err(|err| JvmErr::Arg(format!("invalid service config json: {err}")))?;
            let resp = s
                .rt
                .block_on(s.inner.set_service_config(&req))
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            serde_json::to_string(&resp).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeWaitForIdle(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    idle_time_ms: jlong,
    timeout_ms: jlong,
) -> jboolean {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(
                s.inner
                    .wait_for_idle(idle_time_ms.max(0) as u64, timeout_ms.max(0) as u64),
            )
            .map_err(|err| JvmErr::Assertion(err.to_string()))
        })
    }
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetRotation<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    rotation: JString<'local>,
) -> jboolean {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let r = req_string(e, &rotation, "rotation")?;
            let parsed = parse_rotation(&r)?;
            s.rt.block_on(s.inner.set_rotation(parsed))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeFrameStatsJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    op: JString<'local>,
    window_id: jint,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let op_str = req_string(e, &op, "op")?;
            let req = FrameStatsRequest {
                op: op_str,
                window_id: if window_id >= 0 {
                    Some(window_id)
                } else {
                    None
                },
            };
            let resp = s
                .rt
                .block_on(s.inner.frame_stats(&req))
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            serde_json::to_string(&resp).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeExecuteAndWaitForEventJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    filter_json: JString<'local>,
    timeout_ms: jlong,
    selector_json: JString<'local>,
    action_json: JString<'local>,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let flt_str = req_string(e, &filter_json, "filterJson")?;
            let filter: AccessibilityEventFilter = serde_json::from_str(&flt_str)
                .map_err(|err| JvmErr::Arg(format!("invalid filter json: {err}")))?;
            let sel_opt = opt_string(e, &selector_json)?;
            let act_opt = opt_string(e, &action_json)?;
            let effective_timeout = if timeout_ms > 0 {
                timeout_ms as u64
            } else {
                5000
            };
            let action_pair = match (sel_opt, act_opt) {
                (Some(sel_str), Some(act_str)) => {
                    let selector: Selector = serde_json::from_str(&sel_str)
                        .map_err(|err| JvmErr::Arg(format!("invalid selector json: {err}")))?;
                    let action: AtomicAction = serde_json::from_str(&act_str)
                        .map_err(|err| JvmErr::Arg(format!("invalid action json: {err}")))?;
                    Some((selector, action, Some(effective_timeout)))
                }
                (None, None) => None,
                _ => {
                    return Err(JvmErr::Arg(
                        "selectorJson and actionJson must both be provided or both omitted"
                            .to_owned(),
                    ));
                }
            };
            let resp = s
                .rt
                .block_on(
                    s.inner
                        .execute_and_wait_for_event(action_pair, filter, effective_timeout),
                )
                .map_err(|err| JvmErr::Assertion(err.to_string()))?;
            serde_json::to_string(&resp).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeTakeAccessibilityEventsJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            let events = s.inner.take_accessibility_events();
            serde_json::to_string(&events).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeListDisplaysJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            let resp = s
                .rt
                .block_on(s.inner.list_displays())
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            serde_json::to_string(&resp).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeGrantPermissionAsUser<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    permission: JString<'local>,
    user_id: jint,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let perm = req_string(e, &permission, "permission")?;
            let app = opt_string(e, &app_id)?;
            let uid = u32::try_from(user_id)
                .map_err(|_| JvmErr::Arg(format!("userId must be >= 0, got {user_id}")))?;
            s.rt.block_on(s.inner.grant_permission_as_user(
                &perm,
                uid,
                app.as_deref(),
            ))
            .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeRevokePermissionAsUser<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    permission: JString<'local>,
    user_id: jint,
    app_id: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let perm = req_string(e, &permission, "permission")?;
            let app = opt_string(e, &app_id)?;
            let uid = u32::try_from(user_id)
                .map_err(|_| JvmErr::Arg(format!("userId must be >= 0, got {user_id}")))?;
            s.rt.block_on(s.inner.revoke_permission_as_user(
                &perm,
                uid,
                app.as_deref(),
            ))
            .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeStartRecording(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.rt.block_on(s.inner.start_recording())
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSimulateVirtualTap(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    x: jshort,
    y: jshort,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            let Some(ctrl) = s.inner.virtual_controller().cloned() else {
                return Err(JvmErr::Runtime(
                    "simulateVirtualTap is only available on VirtualLoopback target".to_owned(),
                ));
            };
            s.rt.block_on(ctrl.simulate_human_gesture(x, y, AtomicAction::Tap));
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeStopAndGenerateRecording<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    test_name: JString<'local>,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let name = req_string(e, &test_name, "testName")?;
            let touches = s
                .rt
                .block_on(s.inner.stop_recording())
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            let exchanges = s.inner.store().captured_exchanges();
            let recorder = CausalRecorder::new(s.inner.config().network.redact_headers.clone());
            let artifacts = recorder.correlate_and_generate(&name, touches, exchanges);
            serde_json::to_string(&serde_json::json!({
                "test_name": name,
                "pytest_spec_code": artifacts.pytest_spec_code,
                "wiremock_mappings": artifacts.wiremock_mappings,
            }))
            .map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeSetActiveDisplay(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    display_id: jint,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            s.inner
                .set_active_display(if display_id >= 0 { Some(display_id) } else { None });
            Ok(())
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeGetActiveDisplay(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    unsafe {
        with_session(&mut env, handle, |_e, s| {
            Ok(s.inner.active_display().unwrap_or(-1))
        })
    }
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeEmulateDrivingState<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    state: JString<'local>,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |e, s| {
            let st = req_string(e, &state, "state")?;
            s.rt.block_on(s.inner.emulate_driving_state(&st))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeInjectCarRotary(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    clockwise: jboolean,
    steps: jint,
) {
    unsafe {
        let _ = with_session(&mut env, handle, |_e, s| {
            if steps <= 0 || steps > 50 {
                return Err(JvmErr::Arg(format!(
                    "invalid rotary step count {steps}; expected 1..=50"
                )));
            }
            s.rt.block_on(s.inner.inject_car_rotary(clockwise, steps as u32))
                .map_err(|err| JvmErr::Runtime(err.to_string()))
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_oxium_NativeSession_nativeGetDistractionOptimizedActivitiesJson<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    package_name: JString<'local>,
) -> jstring {
    unsafe {
        with_session(&mut env, handle, |e, s| {
            let pkg = opt_string(e, &package_name)?;
            let activities = s
                .rt
                .block_on(s.inner.get_distraction_optimized_activities(pkg.as_deref()))
                .map_err(|err| JvmErr::Runtime(err.to_string()))?;
            serde_json::to_string(&activities).map_err(|err| JvmErr::Runtime(err.to_string()))
        })
    }
    .map(|s| new_jstring(&mut env, &s))
    .unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_network_modes() {
        assert!(matches!(parse_network_mode("passthrough"), Ok(NetworkMode::Passthrough)));
        assert!(matches!(parse_network_mode("hybrid"), Ok(NetworkMode::Hybrid)));
        assert!(matches!(parse_network_mode("hermetic"), Ok(NetworkMode::Hermetic)));
        assert!(parse_network_mode("invalid").is_err());
    }

    #[test]
    fn parses_appearance_values() {
        assert!(matches!(parse_appearance("dark"), Ok(true)));
        assert!(matches!(parse_appearance("LIGHT"), Ok(false)));
        assert!(parse_appearance("sepia").is_err());
    }

    #[test]
    fn parses_orientations_and_rotations() {
        assert!(parse_orientation("portrait").is_ok());
        assert!(parse_orientation("landscape_left").is_ok());
        assert!(parse_orientation("diagonal").is_err());
        assert!(parse_rotation("freeze_90").is_ok());
        assert!(parse_rotation("unfreeze").is_ok());
        assert!(parse_rotation("bad").is_err());
    }

    #[test]
    fn parses_focus_kind_and_maps_error_classes() {
        assert!(parse_focus_kind("input").is_ok());
        assert!(parse_focus_kind("accessibility").is_ok());
        assert!(parse_focus_kind("other").is_err());
        assert_eq!(JvmErr::Arg("x".into()).class_name(), EXC_ILLEGAL_ARG);
        assert_eq!(JvmErr::Assertion("x".into()).class_name(), EXC_ASSERTION);
        assert_eq!(JvmErr::Runtime("x".into()).class_name(), EXC_RUNTIME);
    }

    #[test]
    fn session_registry_rejects_invalid_and_closed_handles() {
        assert!(get_session(0).is_err());
        assert!(get_session(-1).is_err());
        assert!(get_session(999_999_999).is_err());
        remove_session(0);
        remove_session(-42);
    }

    #[test]
    fn jni_022_class_names_and_bool_abi_invariants() {
        // Guard `jni-sys 0.4.1` `jboolean = bool` ABI compatibility with JNI 1-byte boolean.
        assert_eq!(core::mem::size_of::<jboolean>(), 1);
        assert_eq!(core::mem::align_of::<jboolean>(), 1);
        assert_eq!(core::mem::size_of::<bool>(), 1);

        // Guard compile-time `jni_str!` exception class descriptors match Java FQCNs.
        assert_eq!(EXC_RUNTIME.to_bytes(), b"io/oxium/OxiumException");
        assert_eq!(EXC_ASSERTION.to_bytes(), b"io/oxium/OxiumAssertionError");
        assert_eq!(EXC_ILLEGAL_ARG.to_bytes(), b"java/lang/IllegalArgumentException");
    }

    #[test]
    fn jni_error_conversion_and_unicode_exception_messages() {
        let converted = JvmErr::from(JniError::JavaException);
        assert_eq!(converted.class_name(), EXC_RUNTIME);
        assert!(!converted.message().is_empty());

        let null_converted = JvmErr::from(JniError::NullPtr("test_env"));
        assert_eq!(null_converted.class_name(), EXC_RUNTIME);
        assert!(null_converted.message().contains("test_env"));

        // Ensure `JNIString::from` handles non-ASCII UTF-8 and embedded NUL safely without panicking.
        let unicode_msg = "échec 🚀\0tail";
        let err = JvmErr::Assertion(unicode_msg.to_owned());
        assert_eq!(err.class_name(), EXC_ASSERTION);
        assert_eq!(err.message(), unicode_msg);
        let jni_msg = JNIString::from(err.message());
        assert!(!jni_msg.to_bytes().is_empty());
    }
}
