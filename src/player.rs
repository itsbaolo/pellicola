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
const EVENT_FILE_LOADED: c_int = 8;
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
// Le funzioni di libmpv sono thread-safe; il Mutex in Control evita l'uso dopo la distruzione.
unsafe impl Send for Handle {}

fn command(lib: &Lib, h: RawHandle, args: &[&str]) -> c_int {
    let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
    let mut ptrs: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    unsafe { (lib.command)(h, ptrs.as_ptr()) }
}

/// Comandi al player da altri thread (input dalla finestra, chiusura). Dopo la fine non fa nulla.
#[derive(Clone)]
pub struct Control(Arc<Mutex<Option<Handle>>>);

impl Control {
    pub fn command(&self, args: &[&str]) {
        if let (Some(h), Ok(lib)) = (*self.0.lock().unwrap(), lib()) {
            command(lib, h.0, args);
        }
    }

    pub fn quit(&self) {
        self.command(&["quit"]);
    }
}

pub struct Player {
    lib: &'static Lib,
    h: Handle,
    start: f64,
    control: Control,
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
        // libmpv di default disattiva controlli e scorciatoie. Con `wid` mpv lascia passare
        // mouse e tastiera alla finestra padre: li inoltra Slint con Control::command.
        ("osc", "yes".into()),
        ("input-default-bindings", "yes".into()),
        ("force-window", "yes".into()),
    ];
    for (k, v) in &options {
        unsafe { (lib.set_option_string)(h, cstr(k).as_ptr(), cstr(v).as_ptr()) };
    }
    if unsafe { (lib.initialize)(h) } < 0 {
        unsafe { (lib.terminate_destroy)(h) };
        return Err("Impossibile avviare mpv".into());
    }
    // Il doppio clic mette a schermo intero la finestra Slint, non mpv.
    command(lib, h, &["keybind", "MBTN_LEFT_DBL", "ignore"]);
    command(lib, h, &["loadfile", url]);
    Ok(Player { lib, h: Handle(h), start, control: Control(Arc::new(Mutex::new(Some(Handle(h))))) })
}

/// Nome mpv di un tasto ricevuto da Slint, con i modificatori (es. "ctrl+LEFT").
pub fn key_name(text: &str, ctrl: bool, alt: bool, shift: bool) -> Option<String> {
    use slint::platform::Key;
    let c = text.chars().next()?;
    let special = [
        (Key::LeftArrow, "LEFT"),
        (Key::RightArrow, "RIGHT"),
        (Key::UpArrow, "UP"),
        (Key::DownArrow, "DOWN"),
        (Key::Return, "ENTER"),
        (Key::Space, "SPACE"),
        (Key::Backspace, "BS"),
        (Key::Tab, "TAB"),
        (Key::Home, "HOME"),
        (Key::End, "END"),
        (Key::PageUp, "PGUP"),
        (Key::PageDown, "PGDWN"),
        (Key::Delete, "DEL"),
    ];
    let (name, is_special) = match special.iter().find(|(k, _)| char::from(*k) == c) {
        Some((_, n)) => (n.to_string(), true),
        // '#' in mpv apre un commento: il tasto si chiama SHARP
        None if c == '#' => ("SHARP".into(), false),
        // altri tasti speciali di Slint (F1, Shift da solo...) stanno nell'area privata Unicode
        None if ('\u{F700}'..='\u{F8FF}').contains(&c) || c.is_control() => return None,
        None => (text.to_string(), false),
    };
    // Per i caratteri normali Maiusc è già nel testo ("F" invece di "f")
    let shift = shift && is_special;
    let mods: String = [(ctrl, "ctrl+"), (alt, "alt+"), (shift, "shift+")]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, m)| *m)
        .collect();
    Some(mods + &name)
}

impl Player {
    pub fn control(&self) -> Control {
        self.control.clone()
    }

    /// Attende la fine della riproduzione e restituisce l'ultima posizione in secondi.
    /// `subtitles` (indirizzo, titolo) si aggiungono a file caricato; `progress` riceve la posizione ogni 10 secondi.
    pub fn wait(self, subtitles: &[(String, String)], mut progress: impl FnMut(f64)) -> Result<f64, String> {
        let (lib, h) = (self.lib, self.h.0);
        // Se si chiude prima che il video parta, resta il punto di partenza.
        let mut pos = self.start;
        let mut last_report = std::time::Instant::now();
        let result = loop {
            if last_report.elapsed().as_secs() >= 10 {
                progress(pos);
                last_report = std::time::Instant::now();
            }
            let ev = unsafe { &*(lib.wait_event)(h, 1.0) };
            match ev.id {
                EVENT_SHUTDOWN => break Ok(pos),
                EVENT_FILE_LOADED => {
                    for (url, title) in subtitles {
                        command(lib, h, &["sub-add", url, "auto", title]);
                    }
                }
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
        self.control.0.lock().unwrap().take();
        unsafe { (lib.terminate_destroy)(h) };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::key_name;
    use slint::platform::Key;

    #[test]
    fn nomi_dei_tasti() {
        let k = |key: Key| char::from(key).to_string();
        assert_eq!(key_name(&k(Key::RightArrow), false, false, false).as_deref(), Some("RIGHT"));
        assert_eq!(key_name(&k(Key::LeftArrow), true, false, true).as_deref(), Some("ctrl+shift+LEFT"));
        assert_eq!(key_name(&k(Key::Space), false, false, false).as_deref(), Some("SPACE"));
        assert_eq!(key_name("F", false, false, true).as_deref(), Some("F"));
        assert_eq!(key_name("#", false, false, true).as_deref(), Some("SHARP"));
        assert_eq!(key_name(&k(Key::F1), false, false, false), None);
        assert_eq!(key_name("", false, false, false), None);
    }
}
