//! Riproduzione con libmpv, caricata a runtime da libmpv-2.dll
//! (così il programma parte e si compila anche senza la DLL). Il video lo disegna `video.rs`.

use crate::{details, posters, video};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub type RawHandle = *mut c_void;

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

#[repr(C)]
struct EventProperty {
    name: *const c_char,
    format: c_int,
    data: *const c_void,
}

const EVENT_SHUTDOWN: c_int = 1;
const EVENT_START_FILE: c_int = 6;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_SEEK: c_int = 20;
const EVENT_PLAYBACK_RESTART: c_int = 21;
const EVENT_PROPERTY_CHANGE: c_int = 22;
const END_FILE_REASON_EOF: c_int = 0;
const END_FILE_REASON_ERROR: c_int = 4;
const ERROR_LOADING_FAILED: c_int = -13;
const FORMAT_NONE: c_int = 0;
const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_DOUBLE: c_int = 5;
/// Attesa senza ricevere dati oltre la quale il film è interrotto: mpv, scaricando con curl, aspetterebbe
/// per sempre un server che non risponde (`network-timeout` non ha effetto).
const STALL: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });
/// Attese più brevi non fanno comparire "Caricamento...": a ogni cambio di traccia mpv rilegge il file e si ferma
/// un attimo. Non si evita con `cache-pause` o `cache-pause-wait`: con la rete lenta mpv non segnalerebbe più l'attesa.
const BRIEF: Duration = Duration::from_millis(300);

pub struct Lib {
    create: unsafe extern "C" fn() -> RawHandle,
    set_option_string: unsafe extern "C" fn(RawHandle, *const c_char, *const c_char) -> c_int,
    initialize: unsafe extern "C" fn(RawHandle) -> c_int,
    command_async: unsafe extern "C" fn(RawHandle, u64, *const *const c_char) -> c_int,
    wait_event: unsafe extern "C" fn(RawHandle, f64) -> *const Event,
    observe_property: unsafe extern "C" fn(RawHandle, u64, *const c_char, c_int) -> c_int,
    terminate_destroy: unsafe extern "C" fn(RawHandle),
    pub render_create: unsafe extern "C" fn(*mut RawHandle, RawHandle, *mut video::Param) -> c_int,
    pub render_set_update_callback: unsafe extern "C" fn(RawHandle, extern "C" fn(*mut c_void), *mut c_void),
    pub render_update: unsafe extern "C" fn(RawHandle) -> u64,
    pub render_render: unsafe extern "C" fn(RawHandle, *mut video::Param) -> c_int,
    pub render_free: unsafe extern "C" fn(RawHandle),
    _lib: Library,
}

#[cfg(test)]
pub fn lib() -> Result<&'static Lib, String> {
    Ok(tests::fake_lib())
}

#[cfg(not(test))]
pub fn lib() -> Result<&'static Lib, String> {
    static LIB: OnceLock<Result<Lib, String>> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let lib = Library::new("libmpv-2.dll")
            .map_err(|_| "libmpv-2.dll non trovata: mettila accanto al programma".to_string())?;
        let missing = |e: libloading::Error| format!("libmpv-2.dll non valida: {e}");
        Ok(Lib {
            create: *lib.get(b"mpv_create\0").map_err(missing)?,
            set_option_string: *lib.get(b"mpv_set_option_string\0").map_err(missing)?,
            initialize: *lib.get(b"mpv_initialize\0").map_err(missing)?,
            command_async: *lib.get(b"mpv_command_async\0").map_err(missing)?,
            wait_event: *lib.get(b"mpv_wait_event\0").map_err(missing)?,
            observe_property: *lib.get(b"mpv_observe_property\0").map_err(missing)?,
            terminate_destroy: *lib.get(b"mpv_terminate_destroy\0").map_err(missing)?,
            render_create: *lib.get(b"mpv_render_context_create\0").map_err(missing)?,
            render_set_update_callback: *lib.get(b"mpv_render_context_set_update_callback\0").map_err(missing)?,
            render_update: *lib.get(b"mpv_render_context_update\0").map_err(missing)?,
            render_render: *lib.get(b"mpv_render_context_render\0").map_err(missing)?,
            render_free: *lib.get(b"mpv_render_context_free\0").map_err(missing)?,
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
pub struct Handle(pub RawHandle);
// Le funzioni di libmpv sono thread-safe; il Mutex in Control evita l'uso dopo la distruzione.
unsafe impl Send for Handle {}

impl Handle {
    /// Non aspetta la risposta: chi disegna il video non può restare in attesa di mpv.
    pub fn command(self, args: &[&str]) {
        let Ok(lib) = lib() else { return };
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        unsafe { (lib.command_async)(self.0, 0, ptrs.as_ptr()) };
    }

    /// Solo dopo aver liberato l'eventuale contesto di disegno, altrimenti mpv interrompe il programma.
    pub fn destroy(self) {
        if let Ok(lib) = lib() {
            unsafe { (lib.terminate_destroy)(self.0) };
        }
    }
}

/// Comandi al player da altri thread (barra, chiusura). Dopo la fine non fa nulla.
#[derive(Clone)]
pub struct Control {
    handle: Arc<Mutex<Option<Handle>>>,
    /// Sottotitoli scelti dal menu: da lì in poi non seguono più l'audio.
    subtitles_chosen: Arc<AtomicBool>,
}

impl Control {
    pub fn command(&self, args: &[&str]) {
        if let ["set", "sid", _] = args {
            self.subtitles_chosen.store(true, Ordering::Relaxed);
        }
        if let Some(h) = *self.handle.lock().unwrap() {
            h.command(args);
        }
    }

    pub fn quit(&self) {
        self.command(&["quit"]);
    }
}

/// Aspetto dei sottotitoli, uguale per tutti i film e ricordato su questo PC.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SubtitleStyle {
    /// 0 piccoli, 1 normali, 2 grandi.
    pub size: i32,
    pub yellow: bool,
    /// Riquadro scuro dietro al testo.
    pub boxed: bool,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        SubtitleStyle { size: 1, yellow: false, boxed: false }
    }
}

impl SubtitleStyle {
    fn file() -> std::path::PathBuf {
        posters::data_dir().join("sottotitoli.json")
    }

    pub fn load() -> Self {
        std::fs::read(Self::file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        // Se il disco non si può scrivere lo stile vale fino alla chiusura dell'app.
        let _ = posters::save(&Self::file(), &serde_json::to_vec(self).unwrap_or_default());
    }

    /// Opzioni di mpv. Sui sottotitoli a immagini ha effetto solo la dimensione.
    pub fn options(&self) -> [(&'static str, &'static str); 6] {
        [
            (
                "sub-scale",
                match self.size {
                    0 => "0.75",
                    2 => "1.4",
                    _ => "1",
                },
            ),
            ("sub-color", if self.yellow { "#FFE14D" } else { "#FFFFFF" }),
            ("sub-border-style", if self.boxed { "background-box" } else { "outline-and-shadow" }),
            ("sub-back-color", "#B0000000"),
            // margine del riquadro; senza riquadro sarebbe un'ombra
            ("sub-shadow-offset", if self.boxed { "6" } else { "0" }),
            // I sottotitoli ASS hanno colori propri: si cambiano solo se l'utente ha chiesto altro.
            ("sub-ass-override", if self.yellow || self.boxed { "force" } else { "scale" }),
        ]
    }
}

/// Cosa è cambiato in mpv, da mostrare nella barra.
#[derive(Debug, PartialEq)]
pub enum Change {
    Position(f64),
    Duration(f64),
    Paused(bool),
    Volume(f64),
    Muted(bool),
    Loading(bool),
    Speed(f64),
    /// A decodificare è la scheda video (altrimenti il processore).
    Hardware(bool),
    /// Fotogrammi persi da quando il film è aperto.
    Dropped(i32),
    Chapters(Vec<Chapter>),
    Tracks { audio: Tracks, subtitles: Tracks },
    /// Il film si è fermato: mpv resta acceso e aspetta che la barra lo riapra (`Playback.retry`) o lo chiuda.
    Failed(String),
}

/// Perché il film si è fermato, `None` se è finito davvero. Quando cade la rete mpv non segnala un errore:
/// arriva alla fine dei dati scaricati, come a fine film.
fn failure(end: &EndFile, playing: bool, pos: f64, duration: f64) -> Option<&'static str> {
    match (end.reason, end.error) {
        (END_FILE_REASON_EOF, _) if playing && duration - pos < 60.0 => None,
        (END_FILE_REASON_ERROR, ERROR_LOADING_FAILED) if !playing => {
            Some("Il film non si apre: il server non risponde o il file non c'è più")
        }
        (END_FILE_REASON_ERROR, _) if !playing => Some("Il file del film non si può riprodurre"),
        _ => Some("Il film si è interrotto: controlla la connessione con il server"),
    }
}

/// Tracce tra cui scegliere.
#[derive(Debug, PartialEq, Default)]
pub struct Tracks {
    /// (valore per `aid` o `sid`, nome da mostrare)
    pub list: Vec<(String, String)>,
    /// Posizione nell'elenco di quella in uso, -1 se nessuna.
    pub current: i32,
    /// Quella in uso è fatta di immagini (PGS, DVD): colore e sfondo non si possono cambiare.
    pub pictures: bool,
    /// Sottotitoli adatti all'audio in uso (valore per `sid`), `None` se non c'è ancora un audio.
    automatic: Option<String>,
}

/// Una voce di `track-list`.
#[derive(serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Track {
    id: i64,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    title: String,
    lang: Option<String>,
    #[serde(default)]
    codec: String,
    #[serde(default)]
    demux_channel_count: i32,
    #[serde(default)]
    forced: bool,
    #[serde(default)]
    hearing_impaired: bool,
    #[serde(default)]
    selected: bool,
}

/// Il titolo scritto nel file ripete lingua e formato e porta sigle di chi lo ha fatto:
/// serve solo a riconoscere forzati, non udenti e commento, spesso non segnalati.
impl Track {
    fn titled(&self, words: &[&str]) -> bool {
        let title = self.title.to_lowercase();
        words.iter().any(|w| title.contains(w))
    }
    /// Solo cartelli e battute in lingua straniera.
    fn is_forced(&self) -> bool {
        self.forced || self.titled(&["forced", "forzat", "cartelli", "signs"])
    }
    fn is_hearing_impaired(&self) -> bool {
        self.hearing_impaired || self.titled(&["sdh", "[cc]", "non udenti"])
    }
    fn is_commentary(&self) -> bool {
        self.titled(&["comment"])
    }
    fn is_italian(&self) -> bool {
        details::language(self.lang.as_deref()) == "Italiano"
    }
}

/// Sottotitoli da accendere da soli: con l'audio italiano i forzati italiani, altrimenti quelli italiani completi.
fn automatic_subtitles(all: &[Track]) -> Option<String> {
    let audio = all.iter().find(|t| t.kind == "audio" && t.selected)?;
    let fits = |t: &&Track| {
        t.kind == "sub" && t.is_italian() && !t.is_commentary() && t.is_forced() == audio.is_italian()
    };
    let best = all.iter().filter(fits).min_by_key(|t| t.is_hearing_impaired());
    Some(best.map_or("no".into(), |t| t.id.to_string()))
}

/// Nome dai dati della traccia.
fn label(t: &Track) -> String {
    let lang = t.lang.as_deref();
    let mut name = if t.kind == "audio" {
        let layout = match t.demux_channel_count {
            1 => "mono",
            2 => "stereo",
            6 => "5.1",
            7 => "6.1",
            8 => "7.1",
            _ => "",
        };
        details::audio(lang, &t.codec, layout)
    } else {
        details::language(lang)
    };
    if t.kind == "sub" {
        if t.is_forced() {
            name += " · Forzati";
        } else if t.is_hearing_impaired() {
            name += " · Non udenti";
        }
    }
    if t.is_commentary() {
        name += " · Commento";
    }
    name
}

/// Tracce di un tipo ("audio" o "sub") dalla proprietà `track-list` di mpv, con nomi tutti diversi.
fn tracks(all: &[Track], kind: &str) -> Tracks {
    let found: Vec<&Track> = all.iter().filter(|t| t.kind == kind).collect();
    let mut names: Vec<String> = found.iter().map(|t| label(t)).collect();
    if kind == "sub" {
        // Due uguali: si distinguono dal formato (testo o immagini).
        let plain = names.clone();
        for (name, t) in names.iter_mut().zip(&found) {
            if plain.iter().filter(|p| *p == name).count() > 1 {
                let format = match t.codec.as_str() {
                    "subrip" => "SRT".to_string(),
                    "hdmv_pgs_subtitle" => "PGS".into(),
                    "dvd_subtitle" => "DVD".into(),
                    other => other.to_uppercase(),
                };
                *name += &format!(" · {format}");
            }
        }
    }
    let mut list: Vec<(String, String)> = Vec::new();
    for (i, t) in found.iter().enumerate() {
        // Ancora uguali: "(2)", "(3)"...
        let name = match names[..i].iter().filter(|n| **n == names[i]).count() {
            0 => names[i].clone(),
            n => format!("{} ({})", names[i], n + 1),
        };
        list.push((t.id.to_string(), name));
    }
    let mut current = found.iter().position(|t| t.selected).map_or(-1, |i| i as i32);
    if kind == "sub" && !list.is_empty() {
        list.insert(0, ("no".into(), "Nessuno".into()));
        current += 1;
    }
    let pictures = found.iter().any(|t| t.selected && ["hdmv_pgs_subtitle", "dvd_subtitle"].contains(&t.codec.as_str()));
    let automatic = if kind == "sub" { automatic_subtitles(all) } else { None };
    Tracks { list, current, pictures, automatic }
}

#[derive(Debug, PartialEq, serde::Deserialize)]
pub struct Chapter {
    #[serde(default)]
    pub title: String,
    /// Inizio, in secondi.
    pub time: f64,
}

/// Capitoli dalla proprietà `chapter-list` di mpv; quelli senza nome diventano "Capitolo 3".
fn chapters(json: &str) -> Vec<Chapter> {
    let mut list: Vec<Chapter> = serde_json::from_str(json).unwrap_or_default();
    for (i, c) in list.iter_mut().enumerate().filter(|(_, c)| c.title.trim().is_empty()) {
        c.title = format!("Capitolo {}", i + 1);
    }
    list
}

/// Proprietà seguite: la posizione nell'elenco (+1) è il numero con cui mpv le rimanda.
const OBSERVED: [(&CStr, c_int); 12] = [
    (c"time-pos", FORMAT_DOUBLE),
    (c"duration", FORMAT_DOUBLE),
    (c"pause", FORMAT_FLAG),
    (c"volume", FORMAT_DOUBLE),
    (c"mute", FORMAT_FLAG),
    (c"paused-for-cache", FORMAT_FLAG),
    (c"speed", FORMAT_DOUBLE),
    // elenchi in JSON
    (c"chapter-list", FORMAT_STRING),
    (c"track-list", FORMAT_STRING),
    (c"hwdec-current", FORMAT_STRING),
    (c"frame-drop-count", FORMAT_STRING),
    // fin dove è scaricato il film: cambia solo se arrivano dati
    (c"demuxer-cache-time", FORMAT_DOUBLE),
];
const DOWNLOADED: u64 = OBSERVED.len() as u64;

fn change(ev: &Event) -> Option<Change> {
    let p = unsafe { &*(ev.data as *const EventProperty) };
    if p.format == FORMAT_NONE {
        return None; // non ancora disponibile
    }
    let number = || unsafe { *(p.data as *const f64) };
    let flag = || unsafe { *(p.data as *const c_int) != 0 };
    let text = || unsafe { CStr::from_ptr(*(p.data as *const *const c_char)) }.to_string_lossy();
    match ev.reply_userdata {
        1 => Some(Change::Position(number())),
        2 => Some(Change::Duration(number())),
        3 => Some(Change::Paused(flag())),
        4 => Some(Change::Volume(number())),
        5 => Some(Change::Muted(flag())),
        6 => Some(Change::Loading(flag())),
        7 => Some(Change::Speed(number())),
        8 => Some(Change::Chapters(chapters(&text()))),
        9 => {
            let all: Vec<Track> = serde_json::from_str(&text()).unwrap_or_default();
            Some(Change::Tracks { audio: tracks(&all, "audio"), subtitles: tracks(&all, "sub") })
        }
        10 => Some(Change::Hardware(text() != "no")),
        11 => Some(Change::Dropped(text().parse().unwrap_or(0))),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum End {
    /// Arrivato in fondo.
    Finished,
    /// Chiuso dall'utente, anche dopo un errore.
    Closed,
    /// La scheda video non riesce a disegnarlo.
    NoVideo,
}

pub struct Player {
    lib: &'static Lib,
    h: Handle,
    start: f64,
    control: Control,
}

/// Prepara la riproduzione da `start` secondi; il film si apre al primo disegno della finestra (`video::open`).
pub fn start(url: &str, auth_header: &str, start: f64, style: &SubtitleStyle) -> Result<Player, String> {
    let lib = lib()?;
    let h = unsafe { (lib.create)() };
    if h.is_null() {
        return Err("Impossibile avviare mpv".into());
    }
    let options = [
        ("vo", "libmpv"),
        ("start", &format!("{start:.1}")),
        // Si riprende dal punto più vicino che si apre subito, anche una decina di secondi prima: quello esatto in 4K
        // costa un secondo. I salti dalla barra restano esatti (`+exact` in `Playback`).
        ("hr-seek", "no"),
        ("http-header-fields", auth_header),
        // Con OpenGL su Windows i fotogrammi decodificati dalla scheda video passano dalla memoria.
        ("hwdec", "d3d11va-copy"),
        ("video-timing-offset", "0"),
        // Controlli e messaggi sono di Slint.
        ("osc", "no"),
        ("osd-level", "0"),
        // Ogni film parte in italiano, se c'è; i sottotitoli li accende `wait` in base all'audio.
        ("alang", "ita,it"),
        ("sid", "no"),
        // La barra è visibile in partenza: i sottotitoli le stanno sopra (poi ci pensa `PlayerPage`).
        ("sub-pos", "80"),
    ];
    for (k, v) in options.into_iter().chain(style.options()) {
        unsafe { (lib.set_option_string)(h, cstr(k).as_ptr(), cstr(v).as_ptr()) };
    }
    let h = Handle(h);
    if unsafe { (lib.initialize)(h.0) } < 0 {
        h.destroy();
        return Err("Impossibile avviare mpv".into());
    }
    for (i, (name, format)) in OBSERVED.iter().enumerate() {
        unsafe { (lib.observe_property)(h.0, i as u64 + 1, name.as_ptr(), *format) };
    }
    video::open(h, url);
    let control = Control { handle: Arc::new(Mutex::new(Some(h))), subtitles_chosen: Default::default() };
    Ok(Player { lib, h, start, control })
}

impl Player {
    pub fn control(&self) -> Control {
        self.control.clone()
    }

    /// Segue il film fino alla fine: ultima posizione in secondi e come è finito.
    /// `subtitles` (indirizzo, titolo, lingua) può arrivare anche a film iniziato; `progress` riceve la posizione
    /// ogni 10 secondi, `show` ogni cambiamento da mostrare nella barra.
    pub fn wait(
        self,
        subtitles: Receiver<(String, String, String)>,
        progress: Sender<f64>,
        show: impl Fn(Change),
    ) -> (f64, End) {
        // Se si chiude prima che il video parta, resta il punto di partenza.
        let (mut pos, mut duration) = (self.start, 0.0);
        let mut playing = false;
        // sottotitoli già aggiunti al file aperto; `None` se non è ancora aperto
        let mut added = None;
        let mut external = Vec::new();
        // ultimi sottotitoli accesi da soli
        let mut automatic = None;
        let mut last_report = Instant::now();
        // da quando il film è fermo ad aspettare dati
        let mut waiting: Option<Instant> = None;
        // da quando mpv si è fermato per mancanza di dati, finché "Caricamento..." non compare
        let mut buffering: Option<Instant> = None;
        let end = loop {
            external.extend(subtitles.try_iter());
            if let Some(n) = &mut added {
                for (url, title, lang) in &external[*n..] {
                    self.h.command(&["sub-add", url, "auto", title, lang]);
                }
                *n = external.len();
            }
            if last_report.elapsed().as_secs() >= 10 {
                let _ = progress.send(pos);
                last_report = Instant::now();
            }
            if waiting.is_some_and(|since| since.elapsed() >= STALL) {
                self.h.command(&["stop", "keep-playlist"]);
                let end = EndFile { reason: END_FILE_REASON_ERROR, error: ERROR_LOADING_FAILED };
                let why = failure(&end, playing, pos, duration).unwrap_or_default();
                (playing, added, waiting, buffering) = (false, None, None, None);
                show(Change::Failed(why.into()));
            } else if waiting.is_some_and(|since| since.elapsed() >= Duration::from_secs(1)) {
                // mpv non segnala l'attesa dopo un salto
                show(Change::Loading(true));
            }
            if buffering.take_if(|since| since.elapsed() >= BRIEF).is_some() {
                show(Change::Loading(true));
            }
            let timeout = if buffering.is_some() { BRIEF.as_secs_f64() } else { 1.0 };
            let ev = unsafe { &*(self.lib.wait_event)(self.h.0, timeout) };
            match ev.id {
                EVENT_SHUTDOWN => break End::Closed,
                EVENT_START_FILE | EVENT_SEEK => waiting = Some(Instant::now()),
                EVENT_FILE_LOADED => added = Some(0),
                // primo fotogramma pronto (anche dopo un salto)
                EVENT_PLAYBACK_RESTART => {
                    (playing, waiting, buffering) = (true, None, None);
                    show(Change::Loading(false));
                }
                EVENT_PROPERTY_CHANGE if ev.reply_userdata == DOWNLOADED => {
                    waiting = waiting.map(|_| Instant::now());
                }
                EVENT_PROPERTY_CHANGE => match change(ev) {
                    Some(Change::Loading(_)) if !playing => {}
                    Some(Change::Loading(true)) => (waiting, buffering) = (Some(Instant::now()), Some(Instant::now())),
                    Some(c) => {
                        match c {
                            Change::Loading(_) => (waiting, buffering) = (None, None),
                            Change::Position(p) => pos = p,
                            Change::Duration(d) => duration = d,
                            Change::Tracks { ref subtitles, .. } => {
                                let chosen = self.control.subtitles_chosen.load(Ordering::Relaxed);
                                if let Some(id) = &subtitles.automatic
                                    && !chosen
                                    && automatic.as_ref() != Some(id)
                                {
                                    self.h.command(&["set", "sid", id]);
                                    automatic = Some(id.clone());
                                }
                            }
                            _ => {}
                        }
                        show(c);
                    }
                    None => {}
                },
                EVENT_END_FILE => {
                    let end = unsafe { &*(ev.data as *const EndFile) };
                    // chiuso da noi: segue EVENT_SHUTDOWN
                    if !matches!(end.reason, END_FILE_REASON_EOF | END_FILE_REASON_ERROR) {
                        continue;
                    }
                    let Some(why) = failure(end, playing, pos, duration) else { break End::Finished };
                    (playing, added, waiting, buffering) = (false, None, None, None);
                    show(Change::Failed(why.into()));
                }
                _ => {}
            }
        };
        self.control.handle.lock().unwrap().take();
        (pos, if video::close(self.h) { end } else { End::NoVideo })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    /// Cosa fa il mpv finto: un evento, o niente per un po'. Finiti i passi si chiude.
    enum Step {
        Event(Event),
        Quiet(Duration),
    }

    /// Al posto di mpv: il suo indirizzo fa da `RawHandle`.
    struct Fake {
        steps: VecDeque<Step>,
        /// Ultimo evento dato: deve vivere fino al successivo, come in mpv.
        event: Event,
        commands: Vec<String>,
    }

    pub fn fake_lib() -> &'static Lib {
        unsafe extern "C" fn wait_event(h: RawHandle, _: f64) -> *const Event {
            let fake = unsafe { &mut *(h as *mut Fake) };
            fake.event = match fake.steps.pop_front() {
                Some(Step::Event(e)) => e,
                Some(Step::Quiet(left)) => {
                    let nap = left.min(Duration::from_millis(10));
                    std::thread::sleep(nap);
                    if left > nap {
                        fake.steps.push_front(Step::Quiet(left - nap));
                    }
                    signal(0)
                }
                None => signal(EVENT_SHUTDOWN),
            };
            &fake.event
        }
        unsafe extern "C" fn command_async(h: RawHandle, _: u64, mut args: *const *const c_char) -> c_int {
            let mut words = Vec::new();
            unsafe {
                while !(*args).is_null() {
                    words.push(CStr::from_ptr(*args).to_string_lossy().into_owned());
                    args = args.add(1);
                }
                (*(h as *mut Fake)).commands.push(words.join(" "));
            }
            0
        }
        // `wait` non le usa
        unsafe extern "C" fn create() -> RawHandle {
            unreachable!()
        }
        unsafe extern "C" fn set_option_string(_: RawHandle, _: *const c_char, _: *const c_char) -> c_int {
            unreachable!()
        }
        unsafe extern "C" fn observe_property(_: RawHandle, _: u64, _: *const c_char, _: c_int) -> c_int {
            unreachable!()
        }
        unsafe extern "C" fn initialize(_: RawHandle) -> c_int {
            unreachable!()
        }
        unsafe extern "C" fn render_create(_: *mut RawHandle, _: RawHandle, _: *mut video::Param) -> c_int {
            unreachable!()
        }
        unsafe extern "C" fn render_callback(_: RawHandle, _: extern "C" fn(*mut c_void), _: *mut c_void) {
            unreachable!()
        }
        unsafe extern "C" fn render_update(_: RawHandle) -> u64 {
            unreachable!()
        }
        unsafe extern "C" fn render_render(_: RawHandle, _: *mut video::Param) -> c_int {
            unreachable!()
        }
        unsafe extern "C" fn nothing(_: RawHandle) {}
        static LIB: OnceLock<Lib> = OnceLock::new();
        LIB.get_or_init(|| Lib {
            create,
            set_option_string,
            initialize,
            command_async,
            wait_event,
            observe_property,
            terminate_destroy: nothing,
            render_create,
            render_set_update_callback: render_callback,
            render_update,
            render_render,
            render_free: nothing,
            _lib: libloading::os::windows::Library::this().unwrap().into(),
        })
    }

    fn signal(id: c_int) -> Event {
        Event { id, error: 0, reply_userdata: 0, data: std::ptr::null_mut() }
    }

    fn on(id: c_int) -> Step {
        Step::Event(signal(id))
    }

    fn quiet(millis: u64) -> Step {
        Step::Quiet(Duration::from_millis(millis))
    }

    /// Proprietà numero `id` di `OBSERVED` (da 1). La memoria non si libera: sono pochi byte, solo nei test.
    fn property<T>(id: u64, format: c_int, value: T) -> Step {
        let data = Box::into_raw(Box::new(value)) as *const c_void;
        let property = Box::into_raw(Box::new(EventProperty { name: std::ptr::null(), format, data }));
        Step::Event(Event { id: EVENT_PROPERTY_CHANGE, error: 0, reply_userdata: id, data: property as *mut c_void })
    }

    fn position(secs: f64) -> Step {
        property(1, FORMAT_DOUBLE, secs)
    }

    fn length(secs: f64) -> Step {
        property(2, FORMAT_DOUBLE, secs)
    }

    fn starved(yes: bool) -> Step {
        property(6, FORMAT_FLAG, yes as c_int)
    }

    fn end_file(reason: c_int) -> Step {
        let data = Box::into_raw(Box::new(EndFile { reason, error: 0 })) as *mut c_void;
        Step::Event(Event { id: EVENT_END_FILE, error: 0, reply_userdata: 0, data })
    }

    struct Seen {
        pos: f64,
        end: End,
        /// Senza ripetizioni di fila.
        shown: Vec<Change>,
        commands: Vec<String>,
    }

    /// Un film ripreso da 100 secondi, seguito da `Player::wait`.
    fn play(steps: impl IntoIterator<Item = Step>, external: &[&str], chosen: bool) -> Seen {
        let fake = Fake { steps: steps.into_iter().collect(), event: signal(0), commands: Vec::new() };
        let raw = Box::into_raw(Box::new(fake));
        let h = Handle(raw as RawHandle);
        let control = Control { handle: Arc::new(Mutex::new(Some(h))), subtitles_chosen: Arc::new(chosen.into()) };
        let player = Player { lib: fake_lib(), h, start: 100.0, control: control.clone() };
        let (send, subtitles) = std::sync::mpsc::channel();
        for url in external {
            send.send((url.to_string(), "Titolo".into(), "ita".into())).unwrap();
        }
        let shown = RefCell::new(Vec::new());
        let (pos, end) = player.wait(subtitles, std::sync::mpsc::channel().0, |c| shown.borrow_mut().push(c));
        assert!(control.handle.lock().unwrap().is_none()); // dopo la fine i comandi non fanno nulla
        let mut shown = shown.into_inner();
        shown.dedup();
        Seen { pos, end, shown, commands: unsafe { Box::from_raw(raw) }.commands }
    }

    #[test]
    fn come_finisce_un_film() {
        // chiuso prima di partire: resta il punto di ripresa
        let s = play([on(EVENT_START_FILE)], &[], false);
        assert!(s.pos == 100.0 && s.end == End::Closed && s.shown.is_empty());

        let s = play([on(EVENT_PLAYBACK_RESTART), length(7200.0), position(7199.0), end_file(END_FILE_REASON_EOF)], &[], false);
        assert!(s.pos == 7199.0 && s.end == End::Finished);

        // rete caduta a metà: errore, ma mpv resta acceso finché non si riprova o si chiude
        let s = play(
            [on(EVENT_PLAYBACK_RESTART), length(7200.0), position(600.0), end_file(END_FILE_REASON_EOF), position(601.0)],
            &[],
            false,
        );
        assert!(s.pos == 601.0 && s.end == End::Closed);
        assert!(s.shown.iter().any(|c| matches!(c, Change::Failed(why) if why.contains("interrotto"))));
    }

    #[test]
    fn server_che_non_risponde() {
        let s = play([on(EVENT_START_FILE), quiet(3000)], &[], false);
        let [Change::Loading(true), Change::Failed(why)] = &s.shown[..] else { panic!("{:?}", s.shown) };
        assert!(why.contains("non si apre"));
        assert_eq!(s.commands, ["stop keep-playlist"]); // una volta sola
        assert_eq!(s.pos, 100.0);
    }

    #[test]
    fn rete_lenta_ma_viva() {
        // finché arrivano dati il film non si ferma, anche oltre STALL
        let data = || property(DOWNLOADED, FORMAT_DOUBLE, 1.0);
        let s = play([on(EVENT_START_FILE), quiet(1200), data(), quiet(1200), data(), quiet(200)], &[], false);
        assert_eq!(s.shown, [Change::Loading(true)]);
        assert!(s.commands.is_empty());
    }

    #[test]
    fn caricamento_solo_se_dura() {
        let s = play([on(EVENT_PLAYBACK_RESTART), starved(true), starved(false), quiet(500)], &[], false);
        assert_eq!(s.shown, [Change::Loading(false)]);
        let s = play([on(EVENT_PLAYBACK_RESTART), starved(true), quiet(600), starved(false)], &[], false);
        assert_eq!(s.shown, [Change::Loading(false), Change::Loading(true), Change::Loading(false)]);
        // prima del primo fotogramma non conta
        assert_eq!(play([starved(true), quiet(500)], &[], false).shown, []);
    }

    #[test]
    fn sottotitoli_durante_il_film() {
        // quelli in file separati si aggiungono a ogni apertura del file, anche dopo "Riprova"
        let add = "sub-add http://nas/1.srt auto Titolo ita";
        assert!(play([on(EVENT_START_FILE)], &["http://nas/1.srt"], false).commands.is_empty());
        let s = play([on(EVENT_FILE_LOADED), quiet(20), on(EVENT_FILE_LOADED), quiet(20)], &["http://nas/1.srt"], false);
        assert_eq!(s.commands, [add, add]);

        // quelli adatti all'audio si accendono una volta sola, e mai dopo una scelta dal menu
        let tracks = || {
            let json = c"[{\"id\":1,\"type\":\"audio\",\"lang\":\"ita\",\"selected\":true},{\"id\":4,\"type\":\"sub\",\"lang\":\"ita\",\"title\":\"Forced\"}]";
            property(9, FORMAT_STRING, json.as_ptr())
        };
        assert_eq!(play([tracks(), tracks()], &[], false).commands, ["set sid 4"]);
        assert!(play([tracks()], &[], true).commands.is_empty());
    }

    #[test]
    fn capitoli_di_mpv() {
        let c = |title: &str, time| Chapter { title: title.into(), time };
        let json = r#"[{"title":"Inizio","time":0.0},{"time":139.5},{"title":" ","time":300.0}]"#;
        assert_eq!(chapters(json), [c("Inizio", 0.0), c("Capitolo 2", 139.5), c("Capitolo 3", 300.0)]);
        assert_eq!(chapters("[]"), []);
        assert_eq!(chapters(""), []); // proprietà non disponibile
    }

    #[test]
    fn stile_dei_sottotitoli() {
        let read = |json: &str| serde_json::from_str::<SubtitleStyle>(json).unwrap();
        let yellow = SubtitleStyle { yellow: true, ..Default::default() };
        assert_eq!(read(&serde_json::to_string(&yellow).unwrap()), yellow);
        // file incompleto o con un valore strano: si torna al normale
        assert_eq!(read("{}"), SubtitleStyle::default());
        assert!(read(r#"{"size":9}"#).options().contains(&("sub-scale", "1")));
        // gli ASS si toccano solo se serve
        assert!(SubtitleStyle::default().options().contains(&("sub-ass-override", "scale")));
        assert!(yellow.options().contains(&("sub-ass-override", "force")));
    }

    #[test]
    fn nomi_delle_tracce() {
        // titoli presi da file veri
        let all: Vec<Track> = serde_json::from_str(
            r#"[{"id":1,"type":"video","codec":"hevc","selected":true},
                {"id":1,"type":"audio","lang":"ita","title":"AC3 5.1 ITA","codec":"ac3","demux-channel-count":6},
                {"id":2,"type":"audio","lang":"eng","title":"English","codec":"dts","demux-channel-count":2,"selected":true},
                {"id":3,"type":"audio","lang":"eng","title":"ENG Commentary","codec":"aac","demux-channel-count":2},
                {"id":4,"type":"audio","title":"Surround","codec":"eac3","demux-channel-count":4},
                {"id":1,"type":"sub","lang":"ita","title":"Forced ITA Sp33dy94","codec":"ass"},
                {"id":2,"type":"sub","lang":"ita","title":"Dialoghi","codec":"hdmv_pgs_subtitle"},
                {"id":3,"type":"sub","lang":"ita","title":"Cartelli","codec":"hdmv_pgs_subtitle","forced":true},
                {"id":4,"type":"sub","lang":"ita","title":"ITA Completi","codec":"subrip"},
                {"id":5,"type":"sub","lang":"ita","title":"ITA Completi OCR","codec":"subrip"},
                {"id":6,"type":"sub","lang":"en-US","title":"English [CC]","codec":"subrip"}]"#,
        )
        .unwrap();
        let names = |t: &Tracks| t.list.iter().map(|(id, name)| format!("{id} {name}")).collect::<Vec<_>>();
        let audio = tracks(&all, "audio");
        assert_eq!(
            names(&audio),
            [
                "1 Italiano · Dolby Digital 5.1",
                "2 Inglese · DTS Stereo",
                "3 Inglese · AAC Stereo · Commento",
                "4 Lingua non indicata · Dolby Digital+",
            ]
        );
        assert_eq!(audio.current, 1);
        let subtitles = tracks(&all, "sub");
        assert_eq!(
            names(&subtitles),
            [
                "no Nessuno",
                "1 Italiano · Forzati · ASS",
                "2 Italiano · PGS",
                "3 Italiano · Forzati · PGS",
                "4 Italiano · SRT",
                "5 Italiano · SRT (2)",
                "6 Inglese · Non udenti",
            ]
        );
        assert_eq!(subtitles.current, 0); // nessuna accesa
        assert_eq!(tracks(&[], "sub").list, []); // niente "Nessuno" se non c'è scelta
    }

    #[test]
    fn sottotitoli_secondo_l_audio() {
        // (lingua, titolo) dei sottotitoli, numerati da 1; titoli presi da file veri
        let pick = |audio: &str, subs: &[(&str, &str)]| {
            let mut all = vec![serde_json::json!({"id": 1, "type": "audio", "lang": audio, "selected": true})];
            for (i, (lang, title)) in subs.iter().enumerate() {
                all.push(serde_json::json!({"id": i + 1, "type": "sub", "lang": lang, "title": title}));
            }
            let all: Vec<Track> = serde_json::from_value(all.into()).unwrap();
            automatic_subtitles(&all).unwrap()
        };
        let film = [
            ("eng", "English Forced"),
            ("ita", "Dialoghi Non Udenti"),
            ("ita", "Cartelli"),
            ("ita", "italian commentary"),
            ("ita", "Dialoghi"),
            ("eng", "English"),
        ];
        assert_eq!(pick("ita", &film), "3");
        assert_eq!(pick("jpn", &film), "5");
        // mancano quelli adatti
        assert_eq!(pick("ita", &[("ita", "ITA Completi"), ("eng", "Signs")]), "no");
        assert_eq!(pick("eng", &[("eng", "English"), ("ita", "Forced ITA")]), "no");
        assert_eq!(pick("eng", &[("ita", "Italiano [CC]")]), "1"); // meglio che niente
        assert_eq!(automatic_subtitles(&[]), None);
    }

    #[test]
    fn film_finito_o_interrotto() {
        let end = |reason, error| EndFile { reason, error };
        let why = |end: EndFile, playing, pos| failure(&end, playing, pos, 7200.0).unwrap_or("finito");
        assert_eq!(why(end(END_FILE_REASON_EOF, 0), true, 7199.0), "finito");
        assert!(why(end(END_FILE_REASON_EOF, 0), true, 3600.0).contains("interrotto")); // rete caduta a metà
        assert!(why(end(END_FILE_REASON_ERROR, 0), true, 3600.0).contains("interrotto"));
        assert!(why(end(END_FILE_REASON_ERROR, ERROR_LOADING_FAILED), false, 0.0).contains("non si apre"));
        assert!(why(end(END_FILE_REASON_ERROR, -17), false, 0.0).contains("non si può riprodurre"));
    }

    #[test]
    fn cambiamenti_da_mpv() {
        let event = |id: u64, format, data: *const c_void| {
            let mut p = EventProperty { name: std::ptr::null(), format, data };
            change(&Event { id: EVENT_PROPERTY_CHANGE, error: 0, reply_userdata: id, data: &raw mut p as *mut c_void })
        };
        let (number, flag): (f64, c_int) = (61.5, 1);
        let (secs, yes) = (&raw const number as *const c_void, &raw const flag as *const c_void);
        assert_eq!(event(1, FORMAT_DOUBLE, secs), Some(Change::Position(61.5)));
        assert_eq!(event(2, FORMAT_DOUBLE, secs), Some(Change::Duration(61.5)));
        assert_eq!(event(3, FORMAT_FLAG, yes), Some(Change::Paused(true)));
        assert_eq!(event(6, FORMAT_FLAG, yes), Some(Change::Loading(true)));
        let string = |id, s: &CStr| {
            let s = s.as_ptr();
            event(id, FORMAT_STRING, &raw const s as *const c_void)
        };
        assert_eq!(string(10, c"no"), Some(Change::Hardware(false)));
        assert_eq!(string(10, c"d3d11va-copy"), Some(Change::Hardware(true)));
        assert_eq!(string(11, c"3"), Some(Change::Dropped(3)));
        // prima che il file si apra i valori non ci sono
        assert_eq!(event(1, FORMAT_NONE, std::ptr::null()), None);
        // ogni proprietà seguita ha il suo caso, con il formato giusto
        let empty = c"[]".as_ptr();
        for (i, (_, format)) in OBSERVED.iter().enumerate() {
            let data = match *format {
                FORMAT_DOUBLE => secs,
                FORMAT_STRING => &raw const empty as *const c_void,
                _ => yes,
            };
            let id = i as u64 + 1;
            // DOWNLOADED serve solo a `wait`, nella barra non si vede
            assert_eq!(event(id, *format, data).is_some(), id != DOWNLOADED);
        }
    }
}
