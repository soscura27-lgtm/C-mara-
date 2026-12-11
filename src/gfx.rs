//! Gráficos: EGL + OpenGL ES 3. Dibuja la vista previa directo desde el búfer de la cámara
//! (AHardwareBuffer -> EGLImage -> textura externa, sin copiar), con contorno de enfoque y cebra,
//! y luego la interfaz de egui encima.

use crate::camera::PreviewBuf;
use glow::HasContext;
use khronos_egl as egl;
use std::ffi::c_void;
use std::sync::Arc;

const TEXTURE_EXTERNAL_OES: u32 = 0x8D65;
const EGL_NATIVE_BUFFER_ANDROID: u32 = 0x3140;
const EGL_IMAGE_PRESERVED_KHR: i32 = 0x30D2;

type PfnCreateImage =
    unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *mut c_void, *const i32) -> *mut c_void;
type PfnDestroyImage = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;
type PfnClientBuffer = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type PfnTargetTexture = unsafe extern "C" fn(u32, *mut c_void);

struct Ext {
    create_image: PfnCreateImage,
    destroy_image: PfnDestroyImage,
    client_buffer: PfnClientBuffer,
    target_texture: PfnTargetTexture,
}

struct Cached {
    key: usize,
    image: *mut c_void,
    tex: glow::Texture,
    last_use: u64,
}

/// Cómo dibujar la vista previa.
#[derive(Clone, Copy)]
pub struct PreviewStyle {
    /// Rectángulo en píxeles de pantalla (x, y, ancho, alto), origen arriba a la izquierda.
    pub rect: [f32; 4],
    pub ms: [f32; 3],
    pub mt: [f32; 3],
    /// Tercera fila de la homografía (0, 0, 1 sin estabilizador).
    pub mw: [f32; 3],
    pub peaking: bool,
    pub zebra: bool,
    pub peak_color: [f32; 3],
    /// Ruido esperado (sube con el ISO): sube los umbrales del contorno.
    pub noise: f32,
}

/// La posición en la textura sale de una homografía (3 filas): con la fila de abajo (0, 0, 1) es
/// el giro/recorte de siempre; con el estabilizador, además corrige el temblor. La división se
/// hace por píxel, así la perspectiva queda exacta.
const VS: &str = r#"#version 100
attribute vec2 a_pos;
attribute vec2 a_uv;
uniform vec3 u_ms;
uniform vec3 u_mt;
uniform vec3 u_mw;
varying highp vec3 v_h;
void main() {
    vec3 p = vec3(a_uv, 1.0);
    v_h = vec3(dot(u_ms, p), dot(u_mt, p), dot(u_mw, p));
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

/// Contorno de enfoque: un borde está nítido si casi todo su cambio de luz ocurre en 1-2 píxeles.
/// Se compara la pendiente fina (Sobel) con el contraste total a lo ancho del borde (hasta 3
/// píxeles a cada lado, en la dirección del gradiente). Un borde borroso tiene mucho contraste
/// pero repartido: su pendiente fina es baja y no se marca aunque sea muy contrastado (cables
/// blancos, luces). El ruido no llega al contraste mínimo. Solo ASCII dentro del shader: algunos
/// drivers rechazan otros caracteres hasta en comentarios.
const FS: &str = r#"#version 100
#extension GL_OES_EGL_image_external : require
precision highp float;
uniform samplerExternalOES u_tex;
uniform vec2 u_texel;
uniform float u_peaking;
uniform float u_zebra;
uniform vec3 u_peak_color;
uniform float u_noise;
varying highp vec3 v_h;
highp vec2 v_st;
float luma(vec3 c) { return dot(c, vec3(0.299, 0.587, 0.114)); }
float lt(vec2 o) { return luma(texture2D(u_tex, v_st + o * u_texel).rgb); }
float lp(vec2 p) { return luma(texture2D(u_tex, p).rgb); }
void main() {
    v_st = v_h.xy / v_h.z;
    vec3 c = texture2D(u_tex, v_st).rgb;
    if (u_peaking > 0.5) {
        // Focus peaking (ver explicacion en Rust arriba): pendiente fina vs contraste total.
        float tl = lt(vec2(-1.0, -1.0)); float t = lt(vec2(0.0, -1.0)); float tr = lt(vec2(1.0, -1.0));
        float l = lt(vec2(-1.0, 0.0));                                   float r = lt(vec2(1.0, 0.0));
        float bl = lt(vec2(-1.0, 1.0));  float b = lt(vec2(0.0, 1.0));  float br = lt(vec2(1.0, 1.0));
        float gx = ((tr + 2.0 * r + br) - (tl + 2.0 * l + bl)) * 0.25;
        float gy = ((bl + 2.0 * b + br) - (tl + 2.0 * t + tr)) * 0.25;
        float fine = length(vec2(gx, gy));
        if (fine > 0.08 + u_noise) {
            vec2 n = vec2(gx, gy) / fine * u_texel;
            // Lado claro: maximo; lado oscuro: minimo (asi tambien salen las lineas finas).
            float up = max(max(lp(v_st + n), lp(v_st + 2.0 * n)), lp(v_st + 3.0 * n));
            float dn = min(min(lp(v_st - n), lp(v_st - 2.0 * n)), lp(v_st - 3.0 * n));
            float coarse = up - dn;
            float edge = smoothstep(0.14 + u_noise, 0.22 + u_noise, coarse)
                * smoothstep(0.62, 0.90, fine / max(coarse, 0.001))
                * smoothstep(0.09 + u_noise, 0.14 + u_noise, fine);
            c = mix(c, u_peak_color, edge * 0.85);
        }
    }
    if (u_zebra > 0.5 && luma(c) > 0.96) {
        float st = mod(gl_FragCoord.x + gl_FragCoord.y, 18.0);
        if (st < 9.0) { c = vec3(0.05); }
    }
    gl_FragColor = vec4(c, 1.0);
}
"#;

/// Por si el driver rechaza el shader completo: solo la imagen (sin contorno ni cebra).
const FS_SAFE: &str = r#"#version 100
#extension GL_OES_EGL_image_external : require
precision mediump float;
uniform samplerExternalOES u_tex;
varying highp vec3 v_h;
void main() {
    gl_FragColor = vec4(texture2D(u_tex, v_h.xy / v_h.z).rgb, 1.0);
}
"#;

const EGL_RECORDABLE_ANDROID: i32 = 0x3142;

type PfnPresentationTime = unsafe extern "C" fn(*mut c_void, *mut c_void, i64) -> u32;

/// Superficie de entrada del codificador de video (para grabar la imagen estabilizada).
struct EncSurface {
    surface: egl::Surface,
    size: (i32, i32),
}

pub struct Gfx {
    egl: egl::Instance<egl::Static>,
    display: egl::Display,
    config: egl::Config,
    context: egl::Context,
    surface: Option<egl::Surface>,
    pub gl: Arc<glow::Context>,
    pub painter: egui_glow::Painter,
    ext: Option<Ext>,
    prog: glow::Program,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    u_ms: Option<glow::UniformLocation>,
    u_mt: Option<glow::UniformLocation>,
    u_mw: Option<glow::UniformLocation>,
    u_texel: Option<glow::UniformLocation>,
    u_peaking: Option<glow::UniformLocation>,
    u_zebra: Option<glow::UniformLocation>,
    u_tex: Option<glow::UniformLocation>,
    u_peak_color: Option<glow::UniformLocation>,
    u_noise: Option<glow::UniformLocation>,
    cache: Vec<Cached>,
    cache_gen: u64,
    frame: u64,
    fbo: glow::Framebuffer,
    fbo_tex: glow::Texture,
    fbo_size: (i32, i32),
    pub size: (i32, i32),
    enc: Option<EncSurface>,
    presentation_time: Option<PfnPresentationTime>,
    pub recordable: bool,
}

impl Gfx {
    /// Crea EGL/GL y la superficie para `window` (un ANativeWindow*).
    pub fn new(window: *mut c_void) -> Result<Gfx, String> {
        let egl = egl::Instance::new(egl::Static);
        let display = unsafe { egl.get_display(egl::DEFAULT_DISPLAY) }.ok_or("Sin pantalla EGL")?;
        egl.initialize(display).map_err(|e| format!("EGL: {e}"))?;
        let attrs = [
            egl::RED_SIZE,
            8,
            egl::GREEN_SIZE,
            8,
            egl::BLUE_SIZE,
            8,
            egl::ALPHA_SIZE,
            0,
            egl::DEPTH_SIZE,
            0,
            egl::RENDERABLE_TYPE,
            egl::OPENGL_ES3_BIT,
            egl::SURFACE_TYPE,
            egl::WINDOW_BIT,
            EGL_RECORDABLE_ANDROID,
            1,
            egl::NONE,
        ];
        // Primero una configuración que también sirva para dibujar en el codificador de video
        // (estabilizador); si no hay, una normal.
        let recordable = egl.choose_first_config(display, &attrs).ok().flatten();
        let config = match recordable {
            Some(c) => c,
            None => {
                let mut plain = attrs[..attrs.len() - 3].to_vec();
                plain.push(egl::NONE);
                egl.choose_first_config(display, &plain)
                    .map_err(|e| format!("EGL config: {e}"))?
                    .ok_or("No hay configuración EGL compatible")?
            }
        };
        let ctx_attrs = [egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE];
        let context =
            egl.create_context(display, config, None, &ctx_attrs).map_err(|e| format!("Contexto GL: {e}"))?;
        let surface =
            unsafe { egl.create_window_surface(display, config, window as egl::NativeWindowType, None) }
                .map_err(|e| format!("Superficie: {e}"))?;
        egl.make_current(display, Some(surface), Some(surface), Some(context))
            .map_err(|e| format!("make_current: {e}"))?;
        let _ = egl.swap_interval(display, 1);

        // Funciones de GL: primero eglGetProcAddress y, si no la da, directo de libGLESv3.so.
        let gles = unsafe { libc::dlopen(c"libGLESv3.so".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                if let Some(f) = egl.get_proc_address(name) {
                    return f as *const c_void;
                }
                if gles.is_null() {
                    return std::ptr::null();
                }
                match std::ffi::CString::new(name) {
                    Ok(c) => libc::dlsym(gles, c.as_ptr()) as *const c_void,
                    Err(_) => std::ptr::null(),
                }
            })
        };
        let gl = Arc::new(gl);
        let painter =
            egui_glow::Painter::new(gl.clone(), "", None, false).map_err(|e| format!("egui: {e}"))?;

        let presentation_time = egl
            .get_proc_address("eglPresentationTimeANDROID")
            .map(|f| unsafe { std::mem::transmute::<extern "system" fn(), PfnPresentationTime>(f) });
        let ext = unsafe {
            let ci = egl.get_proc_address("eglCreateImageKHR");
            let di = egl.get_proc_address("eglDestroyImageKHR");
            let cb = egl.get_proc_address("eglGetNativeClientBufferANDROID");
            let tt = egl.get_proc_address("glEGLImageTargetTexture2DOES");
            match (ci, di, cb, tt) {
                (Some(ci), Some(di), Some(cb), Some(tt)) => Some(Ext {
                    create_image: std::mem::transmute::<extern "system" fn(), PfnCreateImage>(ci),
                    destroy_image: std::mem::transmute::<extern "system" fn(), PfnDestroyImage>(di),
                    client_buffer: std::mem::transmute::<extern "system" fn(), PfnClientBuffer>(cb),
                    target_texture: std::mem::transmute::<extern "system" fn(), PfnTargetTexture>(tt),
                }),
                _ => None,
            }
        };
        if ext.is_none() {
            log::error!("Faltan extensiones EGLImage: no habrá vista previa");
        }

        let (prog, vao, vbo, fbo, fbo_tex) = unsafe {
            let prog = match Self::compile(&gl, FS) {
                Ok(p) => p,
                Err(e) => {
                    log::error!("El shader de la vista previa falló; se usa uno simple: {e}");
                    Self::compile(&gl, FS_SAFE)?
                }
            };
            let vao = gl.create_vertex_array().map_err(|e| e.to_string())?;
            let vbo = gl.create_buffer().map_err(|e| e.to_string())?;
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_size(glow::ARRAY_BUFFER, 16 * 4, glow::DYNAMIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 16, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, 16, 8);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            let fbo = gl.create_framebuffer().map_err(|e| e.to_string())?;
            let fbo_tex = gl.create_texture().map_err(|e| e.to_string())?;
            (prog, vao, vbo, fbo, fbo_tex)
        };
        let u = |n: &str| unsafe { gl.get_uniform_location(prog, n) };
        let u_noise = u("u_noise");
        let u_mw = u("u_mw");
        let (u_ms, u_mt, u_texel, u_peaking, u_zebra, u_tex, u_peak_color) =
            (u("u_ms"), u("u_mt"), u("u_texel"), u("u_peaking"), u("u_zebra"), u("u_tex"), u("u_peak_color"));

        let mut g = Gfx {
            egl,
            display,
            config,
            context,
            surface: Some(surface),
            gl,
            painter,
            ext,
            prog,
            vao,
            vbo,
            u_ms,
            u_mt,
            u_mw,
            u_texel,
            u_peaking,
            u_zebra,
            u_tex,
            u_peak_color,
            u_noise,
            cache: Vec::new(),
            cache_gen: 0,
            frame: 0,
            fbo,
            fbo_tex,
            fbo_size: (0, 0),
            size: (0, 0),
            enc: None,
            presentation_time,
            recordable: recordable.is_some(),
        };
        g.update_size();
        Ok(g)
    }

    unsafe fn compile(gl: &glow::Context, fs: &str) -> Result<glow::Program, String> {
        unsafe {
            let prog = gl.create_program()?;
            let mut shaders = Vec::new();
            for (kind, src) in [(glow::VERTEX_SHADER, VS), (glow::FRAGMENT_SHADER, fs)] {
                let sh = gl.create_shader(kind)?;
                gl.shader_source(sh, src);
                gl.compile_shader(sh);
                if !gl.get_shader_compile_status(sh) {
                    let log = gl.get_shader_info_log(sh);
                    gl.delete_shader(sh);
                    for old in shaders {
                        gl.delete_shader(old);
                    }
                    gl.delete_program(prog);
                    return Err(format!("Shader: {log}"));
                }
                gl.attach_shader(prog, sh);
                shaders.push(sh);
            }
            gl.bind_attrib_location(prog, 0, "a_pos");
            gl.bind_attrib_location(prog, 1, "a_uv");
            gl.link_program(prog);
            if !gl.get_program_link_status(prog) {
                let log = gl.get_program_info_log(prog);
                for sh in shaders {
                    gl.delete_shader(sh);
                }
                gl.delete_program(prog);
                return Err(format!("Programa: {log}"));
            }
            for sh in shaders {
                gl.detach_shader(prog, sh);
                gl.delete_shader(sh);
            }
            Ok(prog)
        }
    }

    fn update_size(&mut self) {
        if let Some(s) = self.surface {
            let w = self.egl.query_surface(self.display, s, egl::WIDTH).unwrap_or(0);
            let h = self.egl.query_surface(self.display, s, egl::HEIGHT).unwrap_or(0);
            self.size = (w, h);
        }
    }

    pub fn has_surface(&self) -> bool {
        self.surface.is_some()
    }

    /// Nueva ventana (la app volvió al frente).
    pub fn attach(&mut self, window: *mut c_void) -> Result<(), String> {
        self.detach();
        let s = unsafe {
            self.egl.create_window_surface(self.display, self.config, window as egl::NativeWindowType, None)
        }
        .map_err(|e| format!("Superficie: {e}"))?;
        self.egl
            .make_current(self.display, Some(s), Some(s), Some(self.context))
            .map_err(|e| format!("make_current: {e}"))?;
        self.surface = Some(s);
        self.update_size();
        Ok(())
    }

    /// La ventana se va (app en segundo plano). El contexto GL se conserva.
    pub fn detach(&mut self) {
        if let Some(s) = self.surface.take() {
            let _ = self.egl.make_current(self.display, None, None, None);
            let _ = self.egl.destroy_surface(self.display, s);
        }
    }

    pub fn begin_frame(&mut self) {
        self.update_size();
        self.frame += 1;
        unsafe {
            let gl = &self.gl;
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.viewport(0, 0, self.size.0, self.size.1);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
    }

    pub fn swap(&mut self) {
        if let Some(s) = self.surface
            && let Err(e) = self.egl.swap_buffers(self.display, s)
        {
            log::warn!("swap_buffers: {e}");
        }
    }

    /// Textura GL para el búfer de la cámara (se reutiliza: hay pocos búferes que se reciclan).
    fn texture_for(&mut self, buf: &PreviewBuf) -> Option<glow::Texture> {
        if buf.generation != self.cache_gen {
            self.clear_cache();
            self.cache_gen = buf.generation;
        }
        let ext = self.ext.as_ref()?;
        let key = buf.hwb as usize;
        let frame = self.frame;
        if let Some(c) = self.cache.iter_mut().find(|c| c.key == key) {
            c.last_use = frame;
            // Igual que SurfaceTexture: volver a enlazar la imagen en cada cuadro.
            unsafe {
                self.gl.bind_texture(TEXTURE_EXTERNAL_OES, Some(c.tex));
                (ext.target_texture)(TEXTURE_EXTERNAL_OES, c.image);
                self.gl.bind_texture(TEXTURE_EXTERNAL_OES, None);
            }
            return Some(c.tex);
        }
        unsafe {
            let client = (ext.client_buffer)(buf.hwb as *const c_void);
            if client.is_null() {
                return None;
            }
            let attrs = [EGL_IMAGE_PRESERVED_KHR, 1, egl::NONE];
            let image = (ext.create_image)(
                self.display.as_ptr(),
                std::ptr::null_mut(),
                EGL_NATIVE_BUFFER_ANDROID,
                client,
                attrs.as_ptr(),
            );
            if image.is_null() {
                log::warn!("eglCreateImageKHR falló");
                return None;
            }
            let gl = &self.gl;
            let tex = gl.create_texture().ok()?;
            gl.bind_texture(TEXTURE_EXTERNAL_OES, Some(tex));
            gl.tex_parameter_i32(TEXTURE_EXTERNAL_OES, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(TEXTURE_EXTERNAL_OES, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(TEXTURE_EXTERNAL_OES, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(TEXTURE_EXTERNAL_OES, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            (ext.target_texture)(TEXTURE_EXTERNAL_OES, image);
            gl.bind_texture(TEXTURE_EXTERNAL_OES, None);
            if self.cache.len() >= 10
                && let Some(i) = self.cache.iter().enumerate().min_by_key(|(_, c)| c.last_use).map(|(i, _)| i)
            {
                let old = self.cache.swap_remove(i);
                self.free_cached(old);
            }
            self.cache.push(Cached { key, image, tex, last_use: frame });
            Some(tex)
        }
    }

    fn free_cached(&self, c: Cached) {
        unsafe {
            self.gl.delete_texture(c.tex);
            if let Some(ext) = &self.ext {
                (ext.destroy_image)(self.display.as_ptr(), c.image);
            }
        }
    }

    pub fn clear_cache(&mut self) {
        for c in std::mem::take(&mut self.cache) {
            self.free_cached(c);
        }
    }

    /// Dibuja la vista previa en el área indicada de la pantalla (o del FBO activo).
    fn draw_quad(
        &mut self,
        buf: &PreviewBuf,
        rect: [f32; 4],
        target: (i32, i32),
        style: &PreviewStyle,
        plain: bool,
    ) -> bool {
        let Some(tex) = self.texture_for(buf) else { return false };
        let (tw, th) = (target.0 as f32, target.1 as f32);
        let x0 = rect[0] / tw * 2.0 - 1.0;
        let x1 = (rect[0] + rect[2]) / tw * 2.0 - 1.0;
        let y0 = 1.0 - rect[1] / th * 2.0;
        let y1 = 1.0 - (rect[1] + rect[3]) / th * 2.0;
        let verts: [f32; 16] = [
            x0, y0, 0.0, 0.0, //
            x1, y0, 1.0, 0.0, //
            x0, y1, 0.0, 1.0, //
            x1, y1, 1.0, 1.0,
        ];
        let bytes: Vec<u8> = verts.iter().flat_map(|v| v.to_ne_bytes()).collect();
        unsafe {
            let gl = &self.gl;
            gl.disable(glow::BLEND);
            gl.disable(glow::SCISSOR_TEST);
            gl.use_program(Some(self.prog));
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, &bytes);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(TEXTURE_EXTERNAL_OES, Some(tex));
            gl.uniform_1_i32(self.u_tex.as_ref(), 0);
            gl.uniform_3_f32(self.u_ms.as_ref(), style.ms[0], style.ms[1], style.ms[2]);
            gl.uniform_3_f32(self.u_mt.as_ref(), style.mt[0], style.mt[1], style.mt[2]);
            gl.uniform_3_f32(self.u_mw.as_ref(), style.mw[0], style.mw[1], style.mw[2]);
            gl.uniform_2_f32(self.u_texel.as_ref(), 1.0 / buf.w.max(1) as f32, 1.0 / buf.h.max(1) as f32);
            gl.uniform_1_f32(self.u_peaking.as_ref(), if style.peaking && !plain { 1.0 } else { 0.0 });
            gl.uniform_1_f32(self.u_zebra.as_ref(), if style.zebra && !plain { 1.0 } else { 0.0 });
            let pc = style.peak_color;
            gl.uniform_3_f32(self.u_peak_color.as_ref(), pc[0], pc[1], pc[2]);
            gl.uniform_1_f32(self.u_noise.as_ref(), style.noise);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.bind_texture(TEXTURE_EXTERNAL_OES, None);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.use_program(None);
        }
        true
    }

    pub fn draw_preview(&mut self, buf: &PreviewBuf, style: &PreviewStyle) -> bool {
        let size = self.size;
        self.draw_quad(buf, style.rect, size, style, false)
    }

    /// Empieza a dibujar en la superficie del codificador de video (grabación estabilizada).
    pub fn attach_encoder(&mut self, window: *mut c_void) -> Result<(), String> {
        self.detach_encoder();
        if !self.recordable || self.presentation_time.is_none() {
            return Err("La pantalla no permite dibujar en el video".into());
        }
        let s = unsafe {
            self.egl.create_window_surface(self.display, self.config, window as egl::NativeWindowType, None)
        }
        .map_err(|e| format!("Superficie del video: {e}"))?;
        let w = self.egl.query_surface(self.display, s, egl::WIDTH).unwrap_or(0);
        let h = self.egl.query_surface(self.display, s, egl::HEIGHT).unwrap_or(0);
        self.enc = Some(EncSurface { surface: s, size: (w, h) });
        Ok(())
    }

    pub fn detach_encoder(&mut self) {
        if let Some(e) = self.enc.take() {
            // Que la superficie del video no quede activa al destruirla.
            let _ = self.egl.make_current(self.display, self.surface, self.surface, Some(self.context));
            let _ = self.egl.destroy_surface(self.display, e.surface);
        }
    }

    pub fn has_encoder(&self) -> bool {
        self.enc.is_some()
    }

    /// Dibuja un cuadro (con su homografía) en el codificador, con la marca de tiempo de la cámara.
    pub fn draw_to_encoder(&mut self, buf: &PreviewBuf, style: &PreviewStyle, ts: i64) -> bool {
        let Some((surface, size)) = self.enc.as_ref().map(|e| (e.surface, e.size)) else { return false };
        if self.egl.make_current(self.display, Some(surface), Some(surface), Some(self.context)).is_err() {
            return false;
        }
        let _ = self.egl.swap_interval(self.display, 0);
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.gl.viewport(0, 0, size.0, size.1);
        }
        let plain = PreviewStyle { peaking: false, zebra: false, ..*style };
        let ok = self.draw_quad(buf, [0.0, 0.0, size.0 as f32, size.1 as f32], size, &plain, true);
        if ok && let Some(pt) = self.presentation_time {
            unsafe { pt(self.display.as_ptr(), surface.as_ptr(), ts) };
        }
        let swapped = ok && self.egl.swap_buffers(self.display, surface).is_ok();
        // De vuelta a la pantalla.
        let _ = self.egl.make_current(self.display, self.surface, self.surface, Some(self.context));
        if self.surface.is_some() {
            let _ = self.egl.swap_interval(self.display, 1);
            unsafe { self.gl.viewport(0, 0, self.size.0, self.size.1) };
        }
        swapped
    }

    /// Lupa: dibuja ampliada la zona de la vista previa con centro `c` (0..1) y medio tamaño
    /// `half` (en fracción de la vista previa) dentro del rectángulo `dst` (píxeles).
    pub fn draw_loupe(
        &mut self,
        buf: &PreviewBuf,
        style: &PreviewStyle,
        dst: [f32; 4],
        c: (f32, f32),
        half: (f32, f32),
    ) {
        // u = (c.x - half.x) + 2 * half.x * u' ; igual para v. Se compone con la transformación.
        let (ax, bx) = (2.0 * half.0, c.0 - half.0);
        let (ay, by) = (2.0 * half.1, c.1 - half.1);
        let m = |r: [f32; 3]| [r[0] * ax, r[1] * ay, r[0] * bx + r[1] * by + r[2]];
        let zoomed = PreviewStyle { rect: dst, ms: m(style.ms), mt: m(style.mt), mw: m(style.mw), ..*style };
        let size = self.size;
        self.draw_quad(buf, dst, size, &zoomed, false);
    }

    /// Dibuja la vista previa en pequeño y regresa los píxeles RGBA (de arriba hacia abajo).
    /// Sirve para el análisis de la escena (histograma, luna...) y la miniatura de la última foto.
    pub fn read_small(&mut self, buf: &PreviewBuf, style: &PreviewStyle, w: i32, h: i32) -> Option<Vec<u8>> {
        unsafe {
            let gl = self.gl.clone();
            if self.fbo_size != (w, h) {
                gl.bind_texture(glow::TEXTURE_2D, Some(self.fbo_tex));
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA as i32,
                    w,
                    h,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(None),
                );
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
                gl.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(self.fbo_tex),
                    0,
                );
                if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                    return None;
                }
                self.fbo_size = (w, h);
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, w, h);
            let ok = self.draw_quad(buf, [0.0, 0.0, w as f32, h as f32], (w, h), style, true);
            let mut px = vec![0u8; (w * h * 4) as usize];
            if ok {
                gl.read_pixels(
                    0,
                    0,
                    w,
                    h,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut px)),
                );
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.viewport(0, 0, self.size.0, self.size.1);
            if !ok {
                return None;
            }
            // El FBO guarda las filas de abajo hacia arriba en memoria, pero nuestro cuadro pone
            // v=0 arriba (y = +1), así que la fila 0 leída es la de abajo: hay que voltear.
            let row = (w * 4) as usize;
            let mut out = vec![0u8; px.len()];
            for y in 0..h as usize {
                let src = (h as usize - 1 - y) * row;
                out[y * row..y * row + row].copy_from_slice(&px[src..src + row]);
            }
            Some(out)
        }
    }

    /// Pinta la interfaz de egui.
    pub fn paint_ui(&mut self, ppp: f32, prims: &[egui::ClippedPrimitive], delta: &egui::TexturesDelta) {
        let size = [self.size.0.max(1) as u32, self.size.1.max(1) as u32];
        self.painter.paint_and_update_textures(size, ppp, prims, delta);
        for id in &delta.free {
            self.painter.free_texture(*id);
        }
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        self.clear_cache();
        unsafe {
            self.gl.delete_program(self.prog);
            self.gl.delete_vertex_array(self.vao);
            self.gl.delete_buffer(self.vbo);
            self.gl.delete_framebuffer(self.fbo);
            self.gl.delete_texture(self.fbo_tex);
        }
        self.painter.destroy();
        self.detach_encoder();
        self.detach();
        let _ = self.egl.destroy_context(self.display, self.context);
        let _ = self.egl.terminate(self.display);
    }
}
