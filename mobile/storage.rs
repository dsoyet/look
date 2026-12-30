use super::AndroidApp;
use jni::{
    JValue, JavaVM, jni_sig, jni_str,
    objects::{JObject, JString},
};

pub(super) fn request(app: &AndroidApp) -> jni::errors::Result<()> {
    // NativeActivity owns both references until android_main returns.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = app.activity_as_ptr().cast();
    vm.attach_current_thread(|env| -> jni::errors::Result<_> {
        let activity = unsafe { env.as_cast_raw::<JObject>(&activity)? };
        let package = env
            .call_method(
                &activity,
                jni_str!("getPackageName"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        let package = env.cast_local::<JString>(package)?;
        let target = env.new_string(format!("package:{package}"))?;
        let uri = env
            .call_static_method(
                jni_str!("android/net/Uri"),
                jni_str!("parse"),
                jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                &[JValue::Object(&target)],
            )?
            .l()?;
        // Some OEMs expose only the list. Try the action directly, since package
        // visibility can hide a handler from resolveActivity on Android 11+.
        for (action, data) in [
            (
                "android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION",
                uri,
            ),
            (
                "android.settings.MANAGE_ALL_FILES_ACCESS_PERMISSION",
                JObject::null(),
            ),
            ("android.settings.SETTINGS", JObject::null()),
        ] {
            let name = env.new_string(action)?;
            let intent = env.new_object(
                jni_str!("android/content/Intent"),
                jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
                &[JValue::Object(&name), JValue::Object(&data)],
            )?;
            match env.call_method(
                &activity,
                jni_str!("startActivity"),
                jni_sig!("(Landroid/content/Intent;)V"),
                &[JValue::Object(&intent)],
            ) {
                Ok(_) => {
                    log::info!("Storage settings opened action={action}");
                    return Ok(());
                }
                Err(jni::errors::Error::JavaException) => env.exception_clear(),
                Err(e) => return Err(e),
            }
        }
        log::warn!("No storage settings activity available");
        Ok(())
    })
}
