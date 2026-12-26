//! JNI entry points of `com.digitalku.focusflow.core.Native`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::OnceLock;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;

use crate::Host;
use crate::host::{failure, success};

static HOST: OnceLock<Host> = OnceLock::new();

fn text(env: &mut JNIEnv<'_>, s: &JString<'_>) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

/// A panic must not cross into the JVM.
fn guarded(f: impl FnOnce() -> String) -> String {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| failure("FocusFlow hit an internal error"))
}

fn answer(env: &JNIEnv<'_>, s: String) -> jstring {
    env.new_string(s)
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// Open the data folder. Later calls in the same process keep the first one.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_digitalku_focusflow_core_Native_open(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    data_dir: JString<'_>,
    device_name: JString<'_>,
    app_version: JString<'_>,
) -> jstring {
    let dir = text(&mut env, &data_dir);
    let name = text(&mut env, &device_name);
    let version = text(&mut env, &app_version);
    let out = guarded(|| {
        if HOST.get().is_some() {
            return success(serde_json::Value::Null);
        }
        match Host::open(Path::new(&dir), &name, "android", &version) {
            Ok(h) => {
                let _ = HOST.set(h);
                success(serde_json::Value::Null)
            }
            Err(e) => failure(&e),
        }
    });
    answer(&env, out)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_digitalku_focusflow_core_Native_call(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    command: JString<'_>,
) -> jstring {
    let command = text(&mut env, &command);
    let out = guarded(|| match HOST.get() {
        Some(h) => h.call(&command),
        None => failure("FocusFlow is not open"),
    });
    answer(&env, out)
}
