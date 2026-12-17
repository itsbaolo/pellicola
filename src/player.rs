//! Riproduzione con libmpv, caricata a runtime da libmpv-2.dll
//! (così il programma parte e si compila anche senza la DLL).

use libloading::Library;
use std::ffi::{CString, c_char, c_int, c_void};
use std::sync::{Arc, Mutex, OnceLock};

type RawHandle = *mut c_void;

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
}

const EVENT_SHUTDOWN: c_int = 1;
const EVENT_END_FILE: c_int = 7;
const END_FILE_REASON_ERROR: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;

struct Lib {
    create: unsafe extern "C" fn() -> RawHandle,
    set_option_string: unsafe extern "C" fn(RawHandle, *const c_char, *const c_char) -> c_int,
    initialize: unsafe extern "C" fn(RawHandle) -> c_int,
    command: unsafe extern "C" fn(RawHandle, *const *const c_char) -> c_int,
    wait_event: unsafe extern "C" fn(RawHandle, f64) -> *const Event,
    get_property: unsafe extern "C" fn(RawHandle, *const c_char, c_int, *mut c_void) -> c_int,
    terminate_destroy: unsafe extern "C" fn(RawHandle),
    _lib: Library,
}

fn lib() -> Result<&'static Lib, String> {
    static LIB: OnceLock<Result<Lib, String>> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let lib = Library::new("libmpv-2.dll")
            .map_err(|_| "libmpv-2.dll non trovata: mettila accanto al programma".to_string())?;
        let missing = |e: libloading::Error| format!("libmpv-2.dll non valida: {e}");
        Ok(Lib {
            create: *lib.get(b"mpv_create\0").map_err(missing)?,
            set_option_string: *lib.get(b"mpv_set_option_string\0").map_err(missing)?,
            initialize: *lib.get(b"mpv_initialize\0").map_err(missing)?,
            command: *lib.get(b"mpv_command\0").map_err(missing)?,
            wait_event: *lib.get(b"mpv_wait_event\0").map_err(missing)?,
            get_property: *lib.get(b"mpv_get_property\0").map_err(missing)?,
            terminate_destroy: *lib.get(b"mpv_terminate_destroy\0").map_err(missing)?,
            _lib: lib,
        })
    })
    .as_ref()
    .map_err(Clone::clone)
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

#[derive(Clone, Copy)]
struct Handle(RawHandle);
// Le funzioni di libmpv sono thread-safe; il Mutex in Quit evita l'uso dopo la distruzione.
unsafe impl Send for Handle {}

fn command(lib: &Lib, h: RawHandle, args: &[&str]) -> c_int {
    let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
    let mut ptrs: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    unsafe { (lib.command)(h, ptrs.as_ptr()) }
}

/// Permette di chiudere il player da un altro thread (es. alla chiusura della finestra).
#[derive(Clone)]
pub struct Quit(Arc<Mutex<Option<Handle>>>);

impl Quit {
    pub fn quit(&self) {
        if let (Some(h), Ok(lib)) = (*self.0.lock().unwrap(), lib()) {
            command(lib, h.0, &["quit"]);
        }
    }
}

pub struct Player {
    lib: &'static Lib,
    h: Handle,
    quit: Quit,
}

/// Avvia la riproduzione dentro la finestra `wid` (HWND), partendo da `start` secondi.
pub fn start(url: &str, auth_header: &str, start: f64, wid: isize) -> Result<Player, String> {
    let lib = lib()?;
    let h = unsafe { (lib.create)() };
    if h.is_null() {
        return Err("Impossibile avviare mpv".into());
    }
    let options = [
        ("wid", wid.to_string()),
        ("start", format!("{start:.1}")),
        ("http-header-fields", auth_header.to_string()),
        ("hwdec", "auto-safe".into()),
        // libmpv di default disattiva controlli e scorciatoie da tastiera
        ("osc", "yes".into()),
        ("input-default-bindings", "yes".into()),
        ("input-vo-keyboard", "yes".into()),
        ("force-window", "yes".into()),
    ];
    for (k, v) in &options {
        unsafe { (lib.set_option_string)(h, cstr(k).as_ptr(), cstr(v).as_ptr()) };
    }
    if unsafe { (lib.initialize)(h) } < 0 {
        unsafe { (lib.terminate_destroy)(h) };
        return Err("Impossibile avviare mpv".into());
    }
    // Esc di solito esce dallo schermo intero: qui chiude il film. Ignorato se mpv è troppo vecchio.
    command(lib, h, &["keybind", "ESC", "quit"]);
    command(lib, h, &["loadfile", url]);
    Ok(Player { lib, h: Handle(h), quit: Quit(Arc::new(Mutex::new(Some(Handle(h))))) })
}

impl Player {
    pub fn quit_handle(&self) -> Quit {
        self.quit.clone()
    }

    /// Attende la fine della riproduzione e restituisce l'ultima posizione in secondi.
    pub fn wait(self) -> Result<f64, String> {
        let (lib, h) = (self.lib, self.h.0);
        let mut pos = 0.0;
        let result = loop {
            let ev = unsafe { &*(lib.wait_event)(h, 1.0) };
            match ev.id {
                EVENT_SHUTDOWN => break Ok(pos),
                EVENT_END_FILE => {
                    let end = unsafe { &*(ev.data as *const EndFile) };
                    break if end.reason == END_FILE_REASON_ERROR {
                        Err("Impossibile riprodurre il film".into())
                    } else {
                        Ok(pos)
                    };
                }
                _ => {}
            }
            let mut t = 0.0f64;
            let name = cstr("time-pos");
            if unsafe { (lib.get_property)(h, name.as_ptr(), FORMAT_DOUBLE, &mut t as *mut f64 as *mut c_void) } >= 0 {
                pos = t;
            }
        };
        self.quit.0.lock().unwrap().take();
        unsafe { (lib.terminate_destroy)(h) };
        result
    }
}
