//! One application-level store and a lightweight resource monitor per GPU.
use super::*;
use gallery::{disk::Cache, schedule::budget::Pressure};
use jni::{
    JValue, JavaVM, jni_sig, jni_str,
    objects::{JClass, JClassLoader, JObject, JString},
    refs::Global,
};
use std::sync::OnceLock;

static CACHE: OnceLock<Cache> = OnceLock::new();
static BRIDGE: OnceLock<Global<JClass<'static>>> = OnceLock::new();

pub fn disk() -> Option<&'static Cache> {
    CACHE.get()
}

pub fn init(app: &AndroidApp) -> jni::errors::Result<()> {
    // The NativeActivity owns both handles. Only the class is kept globally.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = app.activity_as_ptr().cast();
    vm.attach_current_thread(|env| -> jni::errors::Result<()> {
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
        let name = env.new_string("com.dsoyet.look.Memory")?;
        let class = loader.load_class(env, &name)?;
        let args = [JValue::Object(&activity)];
        env.call_static_method(
            &class,
            jni_str!("init"),
            jni_sig!("(Landroid/app/Activity;)V"),
            &args,
        )?;
        let path = env
            .call_static_method(
                &class,
                jni_str!("path"),
                jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                &args,
            )?
            .l()?;
        let path = PathBuf::from(env.cast_local::<JString>(path)?.to_string()).join("thumbnails");
        let clear = env
            .call_static_method(
                &class,
                jni_str!("clearRequested"),
                jni_sig!("(Landroid/app/Activity;)Z"),
                &args,
            )?
            .z()?;
        let _ = BRIDGE.set(env.new_global_ref(&class)?);
        let budget = if cfg!(feature = "mobile") {
            16_u64 << 30
        } else {
            8_u64 << 30
        };
        let cache = CACHE.get_or_init(|| Cache::new(path, budget));
        if clear {
            std::thread::spawn(move || {
                let result = cache.clear();
                log::info!("Thumbnail storage cleared={}", result.is_ok());
            });
        }
        Ok(())
    })
}

pub struct Monitor(Arc<Mutex<Pressure>>, Arc<Mutex<Option<wgpu::Device>>>);
impl Monitor {
    pub fn new(device: &wgpu::Device) -> Self {
        let state = Arc::new(Mutex::new(Pressure::default()));
        let weak = Arc::downgrade(&state);
        let probe = Arc::new(Mutex::new(Some(device.clone())));
        let owner = probe.clone();
        let _ = std::thread::Builder::new()
            .name("memory".into())
            .spawn(move || {
                #[cfg(any(feature = "scroll-test", feature = "startup-test"))]
                let mut compared = false;
                while let Some(output) = weak.upgrade() {
                    #[cfg(any(feature = "scroll-test", feature = "startup-test"))]
                    if let Some(cache) = disk()
                        && !compared
                        && cache.stats().writes >= 12
                        && let Ok(result) = cache.compare()
                        && result.samples == 4
                    {
                        compared = true;
                        log::info!("M30 compare {result:?}");
                    }
                    let gpu = {
                        let guard = probe.lock().unwrap();
                        let Some(device) = guard.as_ref() else {
                            break;
                        };
                        gallery::android::memory_budget(device)
                    };
                    if let Some(class) = BRIDGE.get()
                        && let Ok(vm) = JavaVM::singleton()
                    {
                        let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
                            let available = env
                                .call_static_method(
                                    &**class,
                                    jni_str!("availableMemory"),
                                    jni_sig!("()J"),
                                    &[],
                                )?
                                .j()?;
                            let trim = env
                                .call_static_method(
                                    &**class,
                                    jni_str!("trimLevel"),
                                    jni_sig!("()I"),
                                    &[],
                                )?
                                .i()?;
                            {
                                let mut value = output.lock().unwrap();
                                if available != 0 {
                                    value.available = available.unsigned_abs();
                                }
                                value.low = available < 0;
                                value.trim = value.trim.max(trim);
                                value.gpu = gpu;
                            }
                            if let Some(cache) = disk() {
                                cache.set_low_storage(
                                    env.call_static_method(
                                        &**class,
                                        jni_str!("storageLow"),
                                        jni_sig!("()Z"),
                                        &[],
                                    )?
                                    .z()?,
                                );
                            }
                            Ok(())
                        });
                    }
                    drop(output);
                    std::thread::sleep(Duration::from_millis(750));
                }
            });
        Self(state, owner)
    }
    pub fn shutdown(&self) {
        // No Vulkan handle is held during the worker's JNI calls or sleep.
        self.1.lock().unwrap().take();
    }
    pub fn latest(&self) -> Pressure {
        let mut state = self.0.lock().unwrap();
        let sample = *state;
        state.trim = 0;
        sample
    }
}

#[cfg(any(feature = "scroll-test", feature = "startup-test"))]
pub fn report() {
    if let Some(cache) = disk() {
        let s = cache.stats();
        log::info!(
            "M30 disk hits={} dynamic={} misses={} reads={} read_bytes={} read_us={} decode_us={} writes={} written_bytes={} write_us={} encode_us={} raw_bytes={} pending={} entries={} bytes={} budget={} free={} evicted={} dropped={} corrupt={} errors={} reason={}",
            s.hits,
            s.dynamic_hits,
            s.misses,
            s.reads,
            s.read_bytes,
            s.read_us,
            s.decode_us,
            s.writes,
            s.written_bytes,
            s.write_us,
            s.encode_us,
            s.raw_bytes,
            s.pending,
            s.entries,
            s.bytes,
            s.budget,
            s.free,
            s.evicted,
            s.dropped,
            s.corrupt,
            s.errors,
            s.reason
        );
    }
}
