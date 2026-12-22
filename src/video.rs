//! Il video di mpv disegnato sotto la scena Slint, nello stesso contesto OpenGL (render API di libmpv).
//! Tutto ciò che tocca OpenGL gira nel notifier di Slint, sul thread dell'interfaccia.

use crate::AppWindow;
use crate::player::{self, Handle, RawHandle};
use slint::{ComponentHandle, GraphicsAPI, RenderingState};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::{Mutex, OnceLock};

/// `mpv_render_param`: elenco chiuso da un elemento con `kind` 0.
#[repr(C)]
pub struct Param {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct GlInit {
    get_proc_address: extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    ctx: *mut c_void,
}

#[repr(C)]
struct Fbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

const END: c_int = 0;
const API_TYPE: c_int = 1;
const GL_INIT_PARAMS: c_int = 2;
const GL_FBO: c_int = 3;
const FLIP_Y: c_int = 4;
const BLOCK_FOR_TARGET_TIME: c_int = 12;
const SKIP_RENDERING: c_int = 13;

fn param<T>(kind: c_int, value: &mut T) -> Param {
    Param { kind, data: value as *mut T as *mut c_void }
}

fn end() -> Param {
    Param { kind: END, data: std::ptr::null_mut() }
}

/// Contesto di disegno di mpv: si usa e si libera solo nel notifier.
struct Context(RawHandle);
unsafe impl Send for Context {}

impl Context {
    fn free(self, lib: &player::Lib) {
        // Ritira l'ultimo fotogramma senza disegnarlo: mpv lo aspetterebbe per 200 ms, e `render_free` con lui.
        let (mut skip, mut block): (c_int, c_int) = (1, 0);
        let mut params = [param(SKIP_RENDERING, &mut skip), param(BLOCK_FOR_TARGET_TIME, &mut block), end()];
        unsafe {
            (lib.render_render)(self.0, params.as_mut_ptr());
            (lib.render_free)(self.0);
        }
    }
}

enum Stage {
    Idle,
    /// Il film si apre dopo aver creato il contesto: senza, mpv rinuncia al video.
    Opening(Handle, String),
    Running(Context),
    Failed,
}

struct Video {
    stage: Stage,
    /// Film finito, da smontare al prossimo disegno: a finestra ridotta a icona arriva quando la si riapre.
    closing: Option<(Context, Handle)>,
}

static VIDEO: Mutex<Video> = Mutex::new(Video { stage: Stage::Idle, closing: None });
static WINDOW: OnceLock<slint::Weak<AppWindow>> = OnceLock::new();

fn redraw() {
    if let Some(w) = WINDOW.get() {
        let _ = w.upgrade_in_event_loop(|ui| ui.window().request_redraw());
    }
}

/// Chiamata da un thread di mpv a ogni fotogramma: qui non si può usare libmpv.
extern "C" fn on_update(_: *mut c_void) {
    redraw();
}

/// Apre il film al prossimo disegno della finestra.
pub fn open(h: Handle, url: &str) {
    VIDEO.lock().unwrap().stage = Stage::Opening(h, url.into());
    redraw();
}

/// Smonta il film e distrugge mpv. Falso se il video non si è potuto disegnare.
pub fn close(h: Handle) -> bool {
    let mut v = VIDEO.lock().unwrap();
    match std::mem::replace(&mut v.stage, Stage::Idle) {
        Stage::Running(ctx) => {
            v.closing = Some((ctx, h));
            redraw();
            true
        }
        stage => {
            drop(v);
            h.destroy();
            !matches!(stage, Stage::Failed)
        }
    }
}

type Getter<'a> = &'a dyn Fn(&CStr) -> *const c_void;

extern "C" fn get_proc(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    unsafe { (*(ctx as *const Getter))(CStr::from_ptr(name)) as *mut c_void }
}

/// Collega il disegno del video alla finestra. Errore se Slint non sta usando OpenGL.
pub fn install(ui: &AppWindow) -> Result<(), slint::SetRenderingNotifierError> {
    let _ = WINDOW.set(ui.as_weak());
    let weak = ui.as_weak();
    ui.window().set_rendering_notifier(move |state, api| {
        let mut v = VIDEO.lock().unwrap();
        match state {
            RenderingState::BeforeRendering => {
                v.finish_closing();
                if let (GraphicsAPI::NativeOpenGL { get_proc_address }, Some(ui)) = (api, weak.upgrade()) {
                    let size = ui.window().size();
                    v.draw(get_proc_address, size.width as c_int, size.height as c_int);
                }
            }
            // La finestra se ne va con il suo contesto OpenGL: dopo non si potrebbe più liberare nulla.
            RenderingState::RenderingTeardown => {
                v.finish_closing();
                if let (Stage::Running(ctx), Ok(lib)) = (std::mem::replace(&mut v.stage, Stage::Idle), player::lib()) {
                    ctx.free(lib);
                }
            }
            _ => {}
        }
    })
}

impl Video {
    fn finish_closing(&mut self) {
        if let (Some((ctx, h)), Ok(lib)) = (self.closing.take(), player::lib()) {
            ctx.free(lib);
            // può metterci qualche istante: fuori dal thread dell'interfaccia
            std::thread::spawn(move || h.destroy());
        }
    }

    fn draw(&mut self, gl: Getter, w: c_int, h: c_int) {
        if let Stage::Opening(handle, url) = &self.stage {
            let handle = *handle;
            self.stage = match create(handle, gl) {
                Some(ctx) => {
                    handle.command(&["loadfile", url]);
                    Stage::Running(ctx)
                }
                None => {
                    handle.command(&["quit"]);
                    Stage::Failed
                }
            };
        }
        let (Stage::Running(ctx), Ok(lib)) = (&self.stage, player::lib()) else { return };
        let mut fbo = Fbo { fbo: 0, w, h, internal_format: 0 };
        // Mai aspettare l'ora del fotogramma: bloccherebbe l'interfaccia.
        let (mut flip, mut block): (c_int, c_int) = (1, 0);
        let mut params =
            [param(GL_FBO, &mut fbo), param(FLIP_Y, &mut flip), param(BLOCK_FOR_TARGET_TIME, &mut block), end()];
        gl_defaults(gl);
        unsafe {
            (lib.render_update)(ctx.0);
            (lib.render_render)(ctx.0, params.as_mut_ptr());
        }
        gl_defaults(gl);
    }
}

fn create(h: Handle, gl: Getter) -> Option<Context> {
    let lib = player::lib().ok()?;
    let mut getter = gl;
    let mut init = GlInit { get_proc_address: get_proc, ctx: &mut getter as *mut Getter as *mut c_void };
    let mut params = [
        Param { kind: API_TYPE, data: c"opengl".as_ptr() as *mut c_void },
        param(GL_INIT_PARAMS, &mut init),
        end(),
    ];
    let mut ctx: RawHandle = std::ptr::null_mut();
    gl_defaults(gl);
    if unsafe { (lib.render_create)(&mut ctx, h.0, params.as_mut_ptr()) } < 0 {
        return None;
    }
    unsafe { (lib.render_set_update_callback)(ctx, on_update, std::ptr::null_mut()) };
    Some(Context(ctx))
}

/// mpv vuole lo stato OpenGL predefinito, e Slint non si aspetta di trovarlo cambiato.
fn gl_defaults(gl: Getter) {
    // Funzioni di OpenGL 3.3, la versione chiesta in `main`: ci sono sempre.
    unsafe {
        let disable: extern "system" fn(u32) = std::mem::transmute(gl(c"glDisable"));
        for cap in [0x0BE2, 0x0C11, 0x0B90, 0x0B44, 0x0B71] {
            disable(cap); // BLEND, SCISSOR_TEST, STENCIL_TEST, CULL_FACE, DEPTH_TEST
        }
        let use_program: extern "system" fn(u32) = std::mem::transmute(gl(c"glUseProgram"));
        use_program(0);
        let active_texture: extern "system" fn(u32) = std::mem::transmute(gl(c"glActiveTexture"));
        active_texture(0x84C0); // TEXTURE0
        let bind_framebuffer: extern "system" fn(u32, u32) = std::mem::transmute(gl(c"glBindFramebuffer"));
        bind_framebuffer(0x8D40, 0); // FRAMEBUFFER
        let color_mask: extern "system" fn(u8, u8, u8, u8) = std::mem::transmute(gl(c"glColorMask"));
        color_mask(1, 1, 1, 1);
    }
}
