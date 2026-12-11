//! Llamadas a las APIs de Android que solo existen en Java (permisos, galería, descargas,
//! vibración...). Todo es JNI directo a clases del sistema: la app no lleva código Java propio.

use android_activity::AndroidApp;
use jni::objects::{GlobalRef, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::{Mutex, OnceLock};

static JVM: OnceLock<JavaVM> = OnceLock::new();
static ACTIVITY: OnceLock<GlobalRef> = OnceLock::new();
static PACKAGE: OnceLock<String> = OnceLock::new();
static SOUND: Mutex<Option<GlobalRef>> = Mutex::new(None);

pub const CAMERA: &str = "android.permission.CAMERA";
pub const RECORD_AUDIO: &str = "android.permission.RECORD_AUDIO";

const FLAG_GRANT_READ_URI_PERMISSION: i32 = 0x0000_0001;
const FLAG_ACTIVITY_NEW_TASK: i32 = 0x1000_0000;

pub fn init(app: &AndroidApp) {
    let Ok(vm) = (unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM) }) else {
        log::error!("No se pudo obtener la JVM");
        return;
    };
    match vm.attach_current_thread_permanently() {
        Ok(env) => {
            let act = unsafe { JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
            match env.new_global_ref(&act) {
                Ok(g) => {
                    let _ = ACTIVITY.set(g);
                }
                Err(e) => log::error!("Referencia global de la actividad: {e}"),
            }
        }
        Err(e) => log::error!("No se pudo enganchar el hilo a la JVM: {e}"),
    }
    let _ = JVM.set(vm);
}

/// Engancha el hilo actual a la JVM para siempre (para hilos de trabajo que usan JNI seguido).
pub fn attach_thread() {
    if let Some(vm) = JVM.get() {
        let _ = vm.attach_current_thread_permanently();
    }
}

/// Ejecuta `f` con un entorno JNI y la actividad. Limpia cualquier excepción de Java.
pub fn with_env<R>(f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<R>) -> Result<R, String> {
    let vm = JVM.get().ok_or_else(|| "JNI sin inicializar".to_string())?;
    let act = ACTIVITY.get().ok_or_else(|| "Sin actividad".to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let res = env.with_local_frame(64, |env| f(env, act.as_obj()));
    match res {
        Ok(v) => Ok(v),
        Err(e) => {
            let mut msg = e.to_string();
            if env.exception_check().unwrap_or(false) {
                if let Ok(ex) = env.exception_occurred() {
                    let _ = env.exception_clear();
                    if let Ok(s) = env.call_method(&ex, "toString", "()Ljava/lang/String;", &[])
                        && let Ok(obj) = s.l()
                    {
                        let js = JString::from(obj);
                        if let Ok(t) = env.get_string(&js) {
                            msg = t.into();
                        }
                    }
                }
                let _ = env.exception_clear();
            }
            log::warn!("JNI: {msg}");
            Err(msg)
        }
    }
}

fn jstr<'a>(env: &mut JNIEnv<'a>, s: &str) -> jni::errors::Result<JString<'a>> {
    env.new_string(s)
}

fn uri_parse<'a>(env: &mut JNIEnv<'a>, s: &str) -> jni::errors::Result<JObject<'a>> {
    let js = jstr(env, s)?;
    env.call_static_method(
        "android/net/Uri",
        "parse",
        "(Ljava/lang/String;)Landroid/net/Uri;",
        &[JValue::Object(&js)],
    )?
    .l()
}

pub fn package_name() -> String {
    PACKAGE
        .get_or_init(|| {
            with_env(|env, act| {
                let s = env.call_method(act, "getPackageName", "()Ljava/lang/String;", &[])?.l()?;
                let s = JString::from(s);
                Ok(env.get_string(&s)?.into())
            })
            .unwrap_or_else(|_| "mx.diego.lente".to_string())
        })
        .clone()
}

/// Fabricante y modelo del equipo (para el EXIF).
pub fn device_names() -> (String, String) {
    with_env(|env, _| {
        let mut get = |field: &str| -> jni::errors::Result<String> {
            let v = env.get_static_field("android/os/Build", field, "Ljava/lang/String;")?.l()?;
            let s = JString::from(v);
            Ok(env.get_string(&s)?.into())
        };
        Ok((get("MANUFACTURER")?, get("MODEL")?))
    })
    .unwrap_or_else(|_| ("Android".into(), "Android".into()))
}

pub fn has_permission(perm: &str) -> bool {
    with_env(|env, act| {
        let p = jstr(env, perm)?;
        let r = env
            .call_method(act, "checkSelfPermission", "(Ljava/lang/String;)I", &[JValue::Object(&p)])?
            .i()?;
        Ok(r == 0)
    })
    .unwrap_or(false)
}

pub fn should_show_rationale(perm: &str) -> bool {
    with_env(|env, act| {
        let p = jstr(env, perm)?;
        env.call_method(
            act,
            "shouldShowRequestPermissionRationale",
            "(Ljava/lang/String;)Z",
            &[JValue::Object(&p)],
        )?
        .z()
    })
    .unwrap_or(false)
}

/// Muestra el diálogo del sistema para pedir permisos (en el hilo de la interfaz de Java).
pub fn request_permissions(app: &AndroidApp, perms: &[&str]) {
    let perms: Vec<String> = perms.iter().map(|s| s.to_string()).collect();
    app.run_on_java_main_thread(Box::new(move || {
        let _ = with_env(|env, act| {
            let arr = env.new_object_array(perms.len() as i32, "java/lang/String", JObject::null())?;
            for (i, p) in perms.iter().enumerate() {
                let s = jstr(env, p)?;
                env.set_object_array_element(&arr, i as i32, &s)?;
            }
            env.call_method(
                act,
                "requestPermissions",
                "([Ljava/lang/String;I)V",
                &[JValue::Object(&arr), JValue::Int(7)],
            )?;
            Ok(())
        });
    }));
}

fn start_activity_with(
    app: &AndroidApp,
    build: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<()> + Send + 'static,
) {
    app.run_on_java_main_thread(Box::new(move || {
        let _ = with_env(|env, act| build(env, act));
    }));
}

fn new_intent<'a>(env: &mut JNIEnv<'a>, action: &str) -> jni::errors::Result<JObject<'a>> {
    let a = jstr(env, action)?;
    env.new_object("android/content/Intent", "(Ljava/lang/String;)V", &[JValue::Object(&a)])
}

pub fn open_app_settings(app: &AndroidApp) {
    let pkg = package_name();
    start_activity_with(app, move |env, act| {
        let intent = new_intent(env, "android.settings.APPLICATION_DETAILS_SETTINGS")?;
        let uri = uri_parse(env, &format!("package:{pkg}"))?;
        env.call_method(
            &intent,
            "setData",
            "(Landroid/net/Uri;)Landroid/content/Intent;",
            &[JValue::Object(&uri)],
        )?;
        env.call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(FLAG_ACTIVITY_NEW_TASK)],
        )?;
        env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
        Ok(())
    });
}

pub fn open_url(app: &AndroidApp, url: &str) {
    let url = url.to_string();
    start_activity_with(app, move |env, act| {
        let intent = new_intent(env, "android.intent.action.VIEW")?;
        let uri = uri_parse(env, &url)?;
        env.call_method(
            &intent,
            "setData",
            "(Landroid/net/Uri;)Landroid/content/Intent;",
            &[JValue::Object(&uri)],
        )?;
        env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
        Ok(())
    });
}

/// Abre una foto o video guardado con la app de galería del sistema.
pub fn view_media(app: &AndroidApp, uri: GlobalRef, mime: &'static str) {
    start_activity_with(app, move |env, act| {
        let intent = new_intent(env, "android.intent.action.VIEW")?;
        let m = jstr(env, mime)?;
        env.call_method(
            &intent,
            "setDataAndType",
            "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(uri.as_obj()), JValue::Object(&m)],
        )?;
        env.call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(FLAG_GRANT_READ_URI_PERMISSION)],
        )?;
        env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
        Ok(())
    });
}

/// Abre la galería en general (cuando todavía no hay foto en esta sesión).
pub fn open_gallery(app: &AndroidApp) {
    start_activity_with(app, move |env, act| {
        let intent = new_intent(env, "android.intent.action.VIEW")?;
        let uri = env
            .get_static_field(
                "android/provider/MediaStore$Images$Media",
                "EXTERNAL_CONTENT_URI",
                "Landroid/net/Uri;",
            )?
            .l()?;
        let m = jstr(env, "image/*")?;
        env.call_method(
            &intent,
            "setDataAndType",
            "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&uri), JValue::Object(&m)],
        )?;
        env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
        Ok(())
    });
}

// ---------------------------------------------------------------- Galería (MediaStore)

fn content_values<'a>(env: &mut JNIEnv<'a>) -> jni::errors::Result<JObject<'a>> {
    env.new_object("android/content/ContentValues", "()V", &[])
}

fn cv_put_str(env: &mut JNIEnv, cv: &JObject, k: &str, v: &str) -> jni::errors::Result<()> {
    let k = jstr(env, k)?;
    let v = jstr(env, v)?;
    env.call_method(
        cv,
        "put",
        "(Ljava/lang/String;Ljava/lang/String;)V",
        &[JValue::Object(&k), JValue::Object(&v)],
    )?;
    Ok(())
}

fn cv_put_int(env: &mut JNIEnv, cv: &JObject, k: &str, v: i32) -> jni::errors::Result<()> {
    let k = jstr(env, k)?;
    let boxed = env
        .call_static_method("java/lang/Integer", "valueOf", "(I)Ljava/lang/Integer;", &[JValue::Int(v)])?
        .l()?;
    env.call_method(
        cv,
        "put",
        "(Ljava/lang/String;Ljava/lang/Integer;)V",
        &[JValue::Object(&k), JValue::Object(&boxed)],
    )?;
    Ok(())
}

fn cv_put_long(env: &mut JNIEnv, cv: &JObject, k: &str, v: i64) -> jni::errors::Result<()> {
    let k = jstr(env, k)?;
    let boxed = env
        .call_static_method("java/lang/Long", "valueOf", "(J)Ljava/lang/Long;", &[JValue::Long(v)])?
        .l()?;
    env.call_method(
        cv,
        "put",
        "(Ljava/lang/String;Ljava/lang/Long;)V",
        &[JValue::Object(&k), JValue::Object(&boxed)],
    )?;
    Ok(())
}

fn resolver<'a>(env: &mut JNIEnv<'a>, act: &JObject) -> jni::errors::Result<JObject<'a>> {
    env.call_method(act, "getContentResolver", "()Landroid/content/ContentResolver;", &[])?.l()
}

/// Crea un archivo pendiente en DCIM/Lente y regresa su Uri y un descriptor abierto para escribir.
pub fn media_create(
    video: bool,
    name: &str,
    mime: &str,
    date_ms: i64,
) -> Result<(GlobalRef, OwnedFd), String> {
    let (uri, fd) = with_env(|env, act| {
        let class = if video {
            "android/provider/MediaStore$Video$Media"
        } else {
            "android/provider/MediaStore$Images$Media"
        };
        let vol = jstr(env, "external_primary")?;
        let collection = env
            .call_static_method(
                class,
                "getContentUri",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&vol)],
            )?
            .l()?;
        let cv = content_values(env)?;
        cv_put_str(env, &cv, "_display_name", name)?;
        cv_put_str(env, &cv, "mime_type", mime)?;
        cv_put_str(env, &cv, "relative_path", "DCIM/Lente")?;
        cv_put_int(env, &cv, "is_pending", 1)?;
        cv_put_long(env, &cv, "datetaken", date_ms)?;
        let cr = resolver(env, act)?;
        let uri = env
            .call_method(
                &cr,
                "insert",
                "(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;",
                &[JValue::Object(&collection), JValue::Object(&cv)],
            )?
            .l()?;
        if uri.is_null() {
            return Ok((None, -1));
        }
        let mode = jstr(env, "rw")?;
        let pfd = env
            .call_method(
                &cr,
                "openFileDescriptor",
                "(Landroid/net/Uri;Ljava/lang/String;)Landroid/os/ParcelFileDescriptor;",
                &[JValue::Object(&uri), JValue::Object(&mode)],
            )?
            .l()?;
        let fd = env.call_method(&pfd, "detachFd", "()I", &[])?.i()?;
        Ok((Some(env.new_global_ref(&uri)?), fd))
    })?;
    match (uri, fd) {
        (Some(uri), fd) if fd >= 0 => Ok((uri, unsafe { OwnedFd::from_raw_fd(fd) })),
        _ => Err("La galería no aceptó el archivo".into()),
    }
}

/// Marca el archivo como terminado para que aparezca en la galería.
pub fn media_publish(uri: &GlobalRef) -> Result<(), String> {
    with_env(|env, act| {
        let cv = content_values(env)?;
        cv_put_int(env, &cv, "is_pending", 0)?;
        let cr = resolver(env, act)?;
        let null = JObject::null();
        env.call_method(
            &cr,
            "update",
            "(Landroid/net/Uri;Landroid/content/ContentValues;Ljava/lang/String;[Ljava/lang/String;)I",
            &[
                JValue::Object(uri.as_obj()),
                JValue::Object(&cv),
                JValue::Object(&null),
                JValue::Object(&null),
            ],
        )?;
        Ok(())
    })
}

pub fn media_delete(uri: &GlobalRef) {
    let _ = with_env(|env, act| {
        let cr = resolver(env, act)?;
        let null = JObject::null();
        env.call_method(
            &cr,
            "delete",
            "(Landroid/net/Uri;Ljava/lang/String;[Ljava/lang/String;)I",
            &[JValue::Object(uri.as_obj()), JValue::Object(&null), JValue::Object(&null)],
        )?;
        Ok(())
    });
}

/// Guarda bytes completos (una foto) en la galería.
pub fn media_save_bytes(name: &str, mime: &str, bytes: &[u8], date_ms: i64) -> Result<GlobalRef, String> {
    use std::io::Write;
    let (uri, fd) = media_create(false, name, mime, date_ms)?;
    let mut file = std::fs::File::from(fd);
    if let Err(e) = file.write_all(bytes).and_then(|_| file.flush()) {
        drop(file);
        media_delete(&uri);
        return Err(format!("No se pudo escribir la foto: {e}"));
    }
    drop(file);
    media_publish(&uri)?;
    Ok(uri)
}

// ---------------------------------------------------------------- Vibración y sonido

pub fn vibrate_click() {
    let _ = with_env(|env, act| {
        let name = jstr(env, "vibrator")?;
        let vib = env
            .call_method(
                act,
                "getSystemService",
                "(Ljava/lang/String;)Ljava/lang/Object;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        if vib.is_null() {
            return Ok(());
        }
        let effect = env
            .call_static_method(
                "android/os/VibrationEffect",
                "createPredefined",
                "(I)Landroid/os/VibrationEffect;",
                &[JValue::Int(0)], // EFFECT_CLICK
            )?
            .l()?;
        env.call_method(&vib, "vibrate", "(Landroid/os/VibrationEffect;)V", &[JValue::Object(&effect)])?;
        Ok(())
    });
}

/// Sonidos del sistema para la cámara (los mismos que usa la cámara de Android).
#[derive(Clone, Copy)]
pub enum Sound {
    Shutter = 0,
    StartRecording = 2,
    StopRecording = 3,
}

pub fn sound_init(app: &AndroidApp) {
    app.run_on_java_main_thread(Box::new(|| {
        let r = with_env(|env, _| {
            let s = env.new_object("android/media/MediaActionSound", "()V", &[])?;
            for k in [0, 2, 3] {
                env.call_method(&s, "load", "(I)V", &[JValue::Int(k)])?;
            }
            env.new_global_ref(&s)
        });
        if let Ok(g) = r
            && let Ok(mut slot) = SOUND.lock()
        {
            *slot = Some(g);
        }
    }));
}

pub fn sound_play(kind: Sound) {
    let Some(s) = SOUND.lock().ok().and_then(|g| g.clone()) else {
        return;
    };
    let _ = with_env(|env, _| {
        env.call_method(s.as_obj(), "play", "(I)V", &[JValue::Int(kind as i32)])?;
        Ok(())
    });
}

// ---------------------------------------------------------------- Voz (leer el tutorial)

static TTS: Mutex<Option<GlobalRef>> = Mutex::new(None);

/// Prepara la voz del sistema (se crea en el hilo principal de Java; tarda un poco en estar lista).
pub fn tts_init(app: &AndroidApp) {
    if TTS.lock().map(|t| t.is_some()).unwrap_or(true) {
        return;
    }
    app.run_on_java_main_thread(Box::new(|| {
        let r = with_env(|env, act| {
            let t = env.new_object(
                "android/speech/tts/TextToSpeech",
                "(Landroid/content/Context;Landroid/speech/tts/TextToSpeech$OnInitListener;)V",
                &[JValue::Object(act), JValue::Object(&JObject::null())],
            )?;
            env.new_global_ref(&t)
        });
        match r {
            Ok(g) => {
                if let Ok(mut slot) = TTS.lock() {
                    *slot = Some(g);
                }
            }
            Err(e) => log::warn!("Voz no disponible: {e}"),
        }
    }));
}

/// Lee el texto en voz alta, despacio y en español. `false` si la voz aún no está lista.
pub fn tts_speak(text: &str) -> bool {
    let Some(t) = TTS.lock().ok().and_then(|g| g.clone()) else { return false };
    with_env(|env, _| {
        let lang = jstr(env, "es")?;
        let country = jstr(env, "MX")?;
        let loc = env.new_object(
            "java/util/Locale",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&lang), JValue::Object(&country)],
        )?;
        let _ =
            env.call_method(t.as_obj(), "setLanguage", "(Ljava/util/Locale;)I", &[JValue::Object(&loc)])?;
        // Un poco más lento que lo normal: más fácil de seguir.
        env.call_method(t.as_obj(), "setSpeechRate", "(F)I", &[JValue::Float(0.82)])?;
        let s = jstr(env, text)?;
        let id = jstr(env, "tutorial")?;
        let r = env
            .call_method(
                t.as_obj(),
                "speak",
                "(Ljava/lang/CharSequence;ILandroid/os/Bundle;Ljava/lang/String;)I",
                &[JValue::Object(&s), JValue::Int(0), JValue::Object(&JObject::null()), JValue::Object(&id)],
            )?
            .i()?;
        Ok(r == 0)
    })
    .unwrap_or(false)
}

pub fn tts_stop() {
    let Some(t) = TTS.lock().ok().and_then(|g| g.clone()) else { return };
    let _ = with_env(|env, _| {
        env.call_method(t.as_obj(), "stop", "()I", &[])?;
        Ok(())
    });
}

pub fn tts_shutdown() {
    let Some(t) = TTS.lock().ok().and_then(|mut g| g.take()) else { return };
    let _ = with_env(|env, _| {
        env.call_method(t.as_obj(), "shutdown", "()V", &[])?;
        Ok(())
    });
}

// ---------------------------------------------------------------- Red y actualizaciones

/// GET HTTP(S) con HttpURLConnection. Regresa (código, cuerpo).
pub fn http_get(url: &str, accept: &str) -> Result<(i32, Vec<u8>), String> {
    with_env(|env, _| {
        let u = jstr(env, url)?;
        let url_obj = env.new_object("java/net/URL", "(Ljava/lang/String;)V", &[JValue::Object(&u)])?;
        let conn = env.call_method(&url_obj, "openConnection", "()Ljava/net/URLConnection;", &[])?.l()?;
        env.call_method(&conn, "setConnectTimeout", "(I)V", &[JValue::Int(12_000)])?;
        env.call_method(&conn, "setReadTimeout", "(I)V", &[JValue::Int(15_000)])?;
        for (k, v) in [("Accept", accept), ("User-Agent", "Lente-Android")] {
            let k = jstr(env, k)?;
            let v = jstr(env, v)?;
            env.call_method(
                &conn,
                "setRequestProperty",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&k), JValue::Object(&v)],
            )?;
        }
        let code = env.call_method(&conn, "getResponseCode", "()I", &[])?.i()?;
        let stream = if code < 400 {
            env.call_method(&conn, "getInputStream", "()Ljava/io/InputStream;", &[])?.l()?
        } else {
            env.call_method(&conn, "getErrorStream", "()Ljava/io/InputStream;", &[])?.l()?
        };
        let mut body = Vec::new();
        if !stream.is_null() {
            let buf = env.new_byte_array(16 * 1024)?;
            let mut tmp = vec![0i8; 16 * 1024];
            loop {
                let n = env.call_method(&stream, "read", "([B)I", &[JValue::Object(&buf)])?.i()?;
                if n < 0 {
                    break;
                }
                env.get_byte_array_region(&buf, 0, &mut tmp[..n as usize])?;
                body.extend(tmp[..n as usize].iter().map(|b| *b as u8));
                if body.len() > 4 * 1024 * 1024 {
                    break;
                }
            }
            env.call_method(&stream, "close", "()V", &[])?;
        }
        if let Ok(http) = env.is_instance_of(&conn, "java/net/HttpURLConnection")
            && http
        {
            env.call_method(&conn, "disconnect", "()V", &[])?;
        }
        Ok((code, body))
    })
}

fn download_manager<'a>(env: &mut JNIEnv<'a>, act: &JObject) -> jni::errors::Result<JObject<'a>> {
    let name = jstr(env, "download")?;
    env.call_method(
        act,
        "getSystemService",
        "(Ljava/lang/String;)Ljava/lang/Object;",
        &[JValue::Object(&name)],
    )?
    .l()
}

/// Descarga con el DownloadManager del sistema (muestra su propia notificación).
pub fn download_enqueue(url: &str, title: &str, file_name: &str) -> Result<i64, String> {
    with_env(|env, act| {
        let dm = download_manager(env, act)?;
        let uri = uri_parse(env, url)?;
        let req = env.new_object(
            "android/app/DownloadManager$Request",
            "(Landroid/net/Uri;)V",
            &[JValue::Object(&uri)],
        )?;
        let t = jstr(env, title)?;
        env.call_method(
            &req,
            "setTitle",
            "(Ljava/lang/CharSequence;)Landroid/app/DownloadManager$Request;",
            &[JValue::Object(&t)],
        )?;
        let d = jstr(env, "Actualización de Lente")?;
        env.call_method(
            &req,
            "setDescription",
            "(Ljava/lang/CharSequence;)Landroid/app/DownloadManager$Request;",
            &[JValue::Object(&d)],
        )?;
        let mime = jstr(env, "application/vnd.android.package-archive")?;
        env.call_method(
            &req,
            "setMimeType",
            "(Ljava/lang/String;)Landroid/app/DownloadManager$Request;",
            &[JValue::Object(&mime)],
        )?;
        env.call_method(
            &req,
            "setNotificationVisibility",
            "(I)Landroid/app/DownloadManager$Request;",
            &[JValue::Int(1)], // VISIBILITY_VISIBLE_NOTIFY_COMPLETED
        )?;
        let dir = jstr(env, "Download")?;
        let name = jstr(env, file_name)?;
        env.call_method(
            &req,
            "setDestinationInExternalFilesDir",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)Landroid/app/DownloadManager$Request;",
            &[JValue::Object(act), JValue::Object(&dir), JValue::Object(&name)],
        )?;
        env.call_method(&dm, "enqueue", "(Landroid/app/DownloadManager$Request;)J", &[JValue::Object(&req)])?
            .j()
    })
}

/// Estado de una descarga: (estado, bytes descargados, bytes totales).
/// Estados: 1 pendiente, 2 descargando, 4 en pausa, 8 lista, 16 falló, 0 ya no existe.
pub fn download_query(id: i64) -> Result<(i32, i64, i64), String> {
    with_env(|env, act| {
        let dm = download_manager(env, act)?;
        let q = env.new_object("android/app/DownloadManager$Query", "()V", &[])?;
        let ids = env.new_long_array(1)?;
        env.set_long_array_region(&ids, 0, &[id])?;
        env.call_method(
            &q,
            "setFilterById",
            "([J)Landroid/app/DownloadManager$Query;",
            &[JValue::Object(&ids)],
        )?;
        let cursor = env
            .call_method(
                &dm,
                "query",
                "(Landroid/app/DownloadManager$Query;)Landroid/database/Cursor;",
                &[JValue::Object(&q)],
            )?
            .l()?;
        if cursor.is_null() {
            return Ok((0, 0, 0));
        }
        let mut out = (0, 0, 0);
        if env.call_method(&cursor, "moveToFirst", "()Z", &[])?.z()? {
            let col = |env: &mut JNIEnv, name: &str| -> jni::errors::Result<i32> {
                let n = jstr(env, name)?;
                env.call_method(&cursor, "getColumnIndex", "(Ljava/lang/String;)I", &[JValue::Object(&n)])?
                    .i()
            };
            let c_status = col(env, "status")?;
            let c_sofar = col(env, "bytes_so_far")?;
            let c_total = col(env, "total_size")?;
            let status = env.call_method(&cursor, "getInt", "(I)I", &[JValue::Int(c_status)])?.i()?;
            let sofar = env.call_method(&cursor, "getLong", "(I)J", &[JValue::Int(c_sofar)])?.j()?;
            let total = env.call_method(&cursor, "getLong", "(I)J", &[JValue::Int(c_total)])?.j()?;
            out = (status, sofar, total);
        }
        env.call_method(&cursor, "close", "()V", &[])?;
        Ok(out)
    })
}

pub fn download_remove(id: i64) {
    let _ = with_env(|env, act| {
        let dm = download_manager(env, act)?;
        let ids = env.new_long_array(1)?;
        env.set_long_array_region(&ids, 0, &[id])?;
        env.call_method(&dm, "remove", "([J)I", &[JValue::Object(&ids)])?;
        Ok(())
    });
}

/// ¿Ya tiene permiso para instalar apps de fuentes desconocidas?
pub fn can_install_packages() -> bool {
    with_env(|env, act| {
        let pm =
            env.call_method(act, "getPackageManager", "()Landroid/content/pm/PackageManager;", &[])?.l()?;
        env.call_method(&pm, "canRequestPackageInstalls", "()Z", &[])?.z()
    })
    .unwrap_or(false)
}

pub fn open_install_permission(app: &AndroidApp) {
    let pkg = package_name();
    start_activity_with(app, move |env, act| {
        let intent = new_intent(env, "android.settings.MANAGE_UNKNOWN_APP_SOURCES")?;
        let uri = uri_parse(env, &format!("package:{pkg}"))?;
        env.call_method(
            &intent,
            "setData",
            "(Landroid/net/Uri;)Landroid/content/Intent;",
            &[JValue::Object(&uri)],
        )?;
        env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
        Ok(())
    });
}

/// Abre el instalador del sistema con el APK descargado.
pub fn install_download(app: &AndroidApp, id: i64) {
    start_activity_with(app, move |env, act| {
        let dm = download_manager(env, act)?;
        let uri = env
            .call_method(&dm, "getUriForDownloadedFile", "(J)Landroid/net/Uri;", &[JValue::Long(id)])?
            .l()?;
        if uri.is_null() {
            return Ok(());
        }
        let intent = new_intent(env, "android.intent.action.VIEW")?;
        let mime = jstr(env, "application/vnd.android.package-archive")?;
        env.call_method(
            &intent,
            "setDataAndType",
            "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&uri), JValue::Object(&mime)],
        )?;
        env.call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(FLAG_GRANT_READ_URI_PERMISSION | FLAG_ACTIVITY_NEW_TASK)],
        )?;
        env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
        Ok(())
    });
}
