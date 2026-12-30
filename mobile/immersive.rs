//! NativeActivity dispatches window updates on Android's UI thread.
use super::AndroidApp;
use jni::{
    JValue, JavaVM, jni_sig, jni_str,
    objects::{JClassLoader, JObject},
};

fn configure(app: &AndroidApp) -> jni::errors::Result<()> {
    // Both handles belong to NativeActivity. Its class is in the framework,
    // so use the application loader to find the bridge in either APK.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = app.activity_as_ptr().cast();
    vm.attach_current_thread(|env| {
        let activity = unsafe { env.as_cast_raw::<JObject>(&activity)? };
        let loader = env
            .call_method(
                &activity,
                jni_str!("getClassLoader"),
                jni_sig!("()Ljava/lang/ClassLoader;"),
                &[],
            )?
            .l()?;
        let loader = env.cast_local::<JClassLoader>(loader)?;
        let name = env.new_string("com.dsoyet.look.Immersive")?;
        let class = loader.load_class(env, &name)?;
        env.call_static_method(
            &class,
            jni_str!("apply"),
            jni_sig!("(Landroid/app/Activity;)V"),
            &[JValue::Object(&activity)],
        )?;
        Ok(())
    })
}

pub(super) fn apply(app: &AndroidApp) {
    let owner = app.clone();
    app.run_on_java_main_thread(Box::new(move || {
        if let Err(error) = configure(&owner) {
            log::warn!("Cannot apply immersive mode: {error}");
        }
    }));
}
