//! Accesso alle API REST di un server Jellyfin.

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use std::time::Duration;

const CLIENT_NAME: &str = "Pellicola";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const KEYRING_SERVICE: &str = "pellicola";
pub const NO_ANSWER: &str = "Il server non risponde";

/// Sessione salvata dopo il login: il token sostituisce la password.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Session {
    pub server_url: String,
    pub user_id: String,
    pub user_name: String,
    pub token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AuthResponse {
    access_token: String,
    user: AuthUser,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AuthUser {
    id: String,
    name: String,
}

/// Protocollo di un indirizzo scritto senza: https per i nomi di dominio, o la password viaggerebbe in chiaro su
/// Internet; http per i server di casa (numeri, nomi locali) e per chi indica la porta, dove https di solito non c'è.
fn default_scheme(address: &str) -> &'static str {
    let host = address.split('/').next().unwrap_or("");
    let public = match host.rsplit_once('.') {
        Some((_, last)) => !host.contains(':') && !matches!(last.to_lowercase().as_str(), "local" | "lan" | "home" | "internal"),
        None => false,
    };
    if public && host.parse::<std::net::Ipv4Addr>().is_err() { "https" } else { "http" }
}

/// Pulisce l'indirizzo inserito: aggiunge il protocollo se manca e toglie la / finale e, se è copiato dal browser,
/// la pagina aperta ("/web/index.html#/home").
pub fn normalize_url(input: &str) -> Result<String, String> {
    let s = input.split(['?', '#']).next().unwrap_or("").trim();
    if s.is_empty() {
        return Err("Inserisci l'indirizzo del server".into());
    }
    let (scheme, rest) = s.split_once("://").unwrap_or_else(|| (default_scheme(s), s));
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix("/index.html").unwrap_or(rest);
    let rest = rest.strip_suffix("/web").unwrap_or(rest).trim_end_matches('/');
    if !matches!(scheme, "http" | "https") || rest.is_empty() {
        return Err("Indirizzo del server non valido".into());
    }
    let s = format!("{scheme}://{rest}");
    reqwest::Url::parse(&s).map_err(|_| "Indirizzo del server non valido".to_string())?;
    Ok(s)
}

/// Intestazione che Jellyfin richiede per identificare il client.
pub fn auth_header(device_id: &str, token: Option<&str>) -> String {
    let device = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
    let mut h = format!(
        r#"MediaBrowser Client="{CLIENT_NAME}", Device="{device}", DeviceId="{device_id}", Version="{VERSION}""#
    );
    if let Some(t) = token {
        h.push_str(&format!(r#", Token="{t}""#));
    }
    h
}

/// Un solo client per tutto il programma: riusa le connessioni già aperte.
fn http_client() -> Result<reqwest::blocking::Client, String> {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c.clone());
    }
    let c = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Errore interno: {e}"))?;
    Ok(CLIENT.get_or_init(|| c).clone())
}

/// Il messaggio di reqwest è in inglese e contiene l'indirizzo completo: non si mostra.
fn offline(e: reqwest::Error) -> String {
    if e.is_timeout() { NO_ANSWER.into() } else { "Server non raggiungibile".into() }
}

/// Esito di una richiesta fatta con la sessione.
fn check(sent: reqwest::Result<reqwest::blocking::Response>) -> Result<reqwest::blocking::Response, String> {
    let resp = sent.map_err(offline)?;
    match resp.status().as_u16() {
        200..=299 => Ok(resp),
        401 => Err("Sessione scaduta: esci e accedi di nuovo".into()),
        code => Err(format!("Il server ha risposto con l'errore {code}")),
    }
}

pub fn login(server: &str, user: &str, password: &str, device_id: &str) -> Result<Session, String> {
    let user = user.trim();
    if user.is_empty() {
        return Err("Inserisci il nome utente".into());
    }
    let base = normalize_url(server)?;
    let resp = http_client()?
        .post(format!("{base}/Users/AuthenticateByName"))
        .header("Authorization", auth_header(device_id, None))
        .json(&serde_json::json!({ "Username": user, "Pw": password }))
        .send()
        .map_err(offline)?;

    match resp.status().as_u16() {
        200..=299 => {}
        401 => return Err("Nome utente o password errati".into()),
        code => return Err(format!("Il server ha risposto con l'errore {code}")),
    }
    let auth: AuthResponse = resp
        .json()
        .map_err(|_| "Risposta non valida: l'indirizzo è di un server Jellyfin?".to_string())?;

    Ok(Session {
        server_url: base,
        user_id: auth.user.id,
        user_name: auth.user.name,
        token: auth.access_token,
    })
}

/// Invalida il token sul server. Errori ignorati: la sessione locale va chiusa comunque.
pub fn logout_on_server(session: &Session, device_id: &str) {
    if let Ok(client) = http_client() {
        let _ = client
            .post(format!("{}/Sessions/Logout", session.server_url))
            .header("Authorization", auth_header(device_id, Some(&session.token)))
            .send();
    }
}

// --- Libreria e riproduzione ---

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct Item {
    pub id: String,
    pub name: String,
    pub production_year: Option<i32>,
    pub run_time_ticks: Option<i64>,
    pub user_data: Option<UserData>,
    // Elenco e singolo film: servono anche alla ricerca.
    pub original_title: Option<String>,
    // Date ISO 8601 (si ordinano come testo): uscita del film e aggiunta alla libreria.
    pub premiere_date: Option<String>,
    pub date_created: Option<String>,
    /// Impronta di ogni immagine, es. {"Primary": "5c1e…"}: cambia quando cambia l'immagine.
    #[serde(default)]
    pub image_tags: std::collections::HashMap<String, String>,
    // I campi qui sotto arrivano solo nella richiesta del singolo film (nell'elenco anche trama per
    // il banner, generi e persone per la ricerca).
    pub overview: Option<String>,
    #[serde(default)]
    pub taglines: Vec<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    pub community_rating: Option<f32>,
    pub critic_rating: Option<f32>,
    pub official_rating: Option<String>,
    #[serde(default)]
    pub studios: Vec<Named>,
    #[serde(default)]
    pub people: Vec<Person>,
    #[serde(default)]
    pub remote_trailers: Vec<Trailer>,
    #[serde(default)]
    pub media_sources: Vec<MediaSource>,
    /// Anteprime della barra, se il server le ha generate: versione -> larghezza -> dati.
    #[serde(default)]
    pub trickplay: std::collections::HashMap<String, std::collections::HashMap<String, Trickplay>>,
}

/// Anteprime a intervalli regolari, raccolte in immagini a griglia.
#[derive(Deserialize, Debug, PartialEq, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct Trickplay {
    /// Misure di una anteprima, in pixel.
    pub width: u32,
    pub height: u32,
    /// Colonne e righe della griglia.
    pub tile_width: u32,
    pub tile_height: u32,
    pub thumbnail_count: u32,
    /// Millisecondi tra un'anteprima e l'altra.
    pub interval: u32,
}

impl Trickplay {
    /// Dove sta l'anteprima di quel secondo: numero della griglia e angolo in pixel.
    pub fn locate(&self, seconds: f32) -> Option<(u32, u32, u32)> {
        let n = ((seconds.max(0.0) * 1000.0) as u32).checked_div(self.interval)?.min(self.thumbnail_count.checked_sub(1)?);
        let grid = n.checked_div(self.tile_width * self.tile_height)?;
        let cell = n % (self.tile_width * self.tile_height);
        Some((grid, cell % self.tile_width * self.width, cell / self.tile_width * self.height))
    }
}

impl Item {
    /// Porta in testa la versione scelta: sottotitoli, dati tecnici e anteprime si leggono dalla prima.
    pub fn choose(&mut self, version: &str) {
        if let Some(i) = self.media_sources.iter().position(|m| m.id == version) {
            self.media_sources.swap(0, i);
        }
    }

    /// Anteprime della prima versione, nella misura più vicina a quella mostrata dalla barra.
    pub fn previews(&self) -> Option<&Trickplay> {
        self.trickplay.get(&self.media_sources.first()?.id)?.values().min_by_key(|t| t.width.abs_diff(320))
    }
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct Named {
    pub name: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct Person {
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// Personaggio interpretato, per gli attori.
    pub role: Option<String>,
    /// Presente se Jellyfin ha la foto.
    pub primary_image_tag: Option<String>,
    /// Actor, Director, Writer...
    #[serde(rename = "Type")]
    pub kind: String,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct Trailer {
    pub name: Option<String>,
    pub url: String,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct MediaSource {
    pub id: String,
    /// "4K", "Director's Cut"... o il nome del file.
    pub name: Option<String>,
    pub container: Option<String>,
    pub size: Option<i64>,
    #[serde(default)]
    pub media_streams: Vec<MediaStream>,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct MediaStream {
    pub index: i32,
    #[serde(rename = "Type")]
    pub kind: String,
    #[serde(default)]
    pub is_external: bool,
    pub codec: Option<String>,
    pub display_title: Option<String>,
    pub language: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub video_range_type: Option<String>,
    pub channel_layout: Option<String>,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct UserData {
    #[serde(default)]
    pub playback_position_ticks: i64,
    /// Film già visto fino in fondo.
    #[serde(default)]
    pub played: bool,
    /// Ultima visione, ISO 8601 (si ordina come testo).
    pub last_played_date: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ItemsResponse {
    items: Vec<Item>,
}

/// Un tick di Jellyfin vale 100 nanosecondi.
pub const TICKS_PER_SEC: f64 = 10_000_000.0;

fn get(s: &Session, device_id: &str, path: &str) -> Result<reqwest::blocking::Response, String> {
    check(
        http_client()?
            .get(format!("{}{path}", s.server_url))
            .header("Authorization", auth_header(device_id, Some(&s.token)))
            .send(),
    )
}

/// Come `offline`: il messaggio di reqwest è in inglese e non si mostra.
fn get_json<T: serde::de::DeserializeOwned>(s: &Session, device_id: &str, path: &str) -> Result<T, String> {
    get(s, device_id, path)?
        .json()
        .map_err(|e| if e.is_timeout() { NO_ANSWER } else { "Risposta del server non valida" }.into())
}

/// Film della libreria, senza le persone: per prepararle il server impiega più di un secondo (`movies_with_people`).
pub fn movies(s: &Session, device_id: &str) -> Result<Vec<Item>, String> {
    library(s, device_id, "OriginalTitle,Genres,DateCreated,Overview")
}

/// Gli stessi film con quello che serve alla ricerca, persone comprese.
pub fn movies_with_people(s: &Session, device_id: &str) -> Result<Vec<Item>, String> {
    library(s, device_id, "OriginalTitle,Genres,People")
}

fn library(s: &Session, device_id: &str, fields: &str) -> Result<Vec<Item>, String> {
    let path = format!(
        // Senza CollapseBoxSetItems=false, se l'utente "raggruppa i film in collezioni"
        // al posto dei film arrivano le raccolte, che non si possono riprodurre.
        "/Users/{}/Items?IncludeItemTypes=Movie&Recursive=true&SortBy=SortName&CollapseBoxSetItems=false\
         &Fields={fields}",
        s.user_id
    );
    Ok(get_json::<ItemsResponse>(s, device_id, &path)?.items)
}

pub fn item(s: &Session, device_id: &str, id: &str) -> Result<Item, String> {
    get_json(s, device_id, &format!("/Users/{}/Items/{id}", s.user_id))
}

pub fn similar(s: &Session, device_id: &str, id: &str) -> Result<Vec<Item>, String> {
    let path = format!("/Items/{id}/Similar?userId={}&limit=12", s.user_id);
    Ok(get_json::<ItemsResponse>(s, device_id, &path)?.items)
}

/// Scheda di un attore, sceneggiatore o regista.
#[derive(Deserialize, Debug, PartialEq, Default)]
#[serde(rename_all = "PascalCase")]
pub struct PersonDetails {
    pub id: String,
    pub name: String,
    /// Biografia (spesso assente).
    pub overview: Option<String>,
    /// Nascita, es. "1963-12-17T23:00:00.0000000Z" (mezzanotte italiana scritta in UTC).
    pub premiere_date: Option<String>,
    /// Morte.
    pub end_date: Option<String>,
    /// Luogo di nascita.
    #[serde(default)]
    pub production_locations: Vec<String>,
    /// Es. {"Imdb": "nm0000093", "Tmdb": "287"}
    #[serde(default)]
    pub provider_ids: std::collections::HashMap<String, String>,
}

pub fn person(s: &Session, device_id: &str, id: &str) -> Result<PersonDetails, String> {
    get_json(s, device_id, &format!("/Users/{}/Items/{id}", s.user_id))
}

/// Film del server in cui compare la persona, dal più recente.
pub fn person_movies(s: &Session, device_id: &str, id: &str) -> Result<Vec<Item>, String> {
    let path = format!(
        "/Users/{}/Items?PersonIds={id}&IncludeItemTypes=Movie&Recursive=true&CollapseBoxSetItems=false\
         &SortBy=ProductionYear,SortName&SortOrder=Descending&Fields=OriginalTitle,Genres,People",
        s.user_id
    );
    Ok(get_json::<ItemsResponse>(s, device_id, &path)?.items)
}

/// Collezioni del server (BoxSet), per nome: solo i dati, i film li dà `collection_movies`.
pub fn collections(s: &Session, device_id: &str) -> Result<Vec<Item>, String> {
    let path =
        format!("/Users/{}/Items?IncludeItemTypes=BoxSet&Recursive=true&SortBy=SortName&Fields=Overview", s.user_id);
    Ok(get_json::<ItemsResponse>(s, device_id, &path)?.items)
}

/// Film di una collezione, in ordine di uscita.
pub fn collection_movies(s: &Session, device_id: &str, id: &str) -> Result<Vec<Item>, String> {
    let path = format!(
        "/Users/{}/Items?ParentId={id}&IncludeItemTypes=Movie&Recursive=true&CollapseBoxSetItems=false\
         &SortBy=PremiereDate,SortName",
        s.user_id
    );
    Ok(get_json::<ItemsResponse>(s, device_id, &path)?.items)
}

/// Immagine ridotta lato server: `kind` è Primary (locandina), Backdrop (sfondo) o Logo (titolo, trasparente).
pub fn image(s: &Session, device_id: &str, id: &str, kind: &str, max_width: u32) -> Result<Vec<u8>, String> {
    let format = if kind == "Logo" { "Png" } else { "Jpg" };
    let path = format!("/Items/{id}/Images/{kind}?maxWidth={max_width}&quality=85&format={format}");
    let bytes = get(s, device_id, &path)?.bytes().map_err(|e| e.to_string())?;
    Ok(bytes.to_vec())
}

/// Una griglia di anteprime (JPEG) della versione `version`.
pub fn previews(s: &Session, device_id: &str, id: &str, version: &str, width: u32, grid: u32) -> Result<Vec<u8>, String> {
    let path = format!("/Videos/{id}/Trickplay/{width}/{grid}.jpg?mediaSourceId={version}");
    let bytes = get(s, device_id, &path)?.bytes().map_err(|e| e.to_string())?;
    Ok(bytes.to_vec())
}

/// Flusso originale del file, senza transcodifica. Con `version` vuota il server dà la prima.
pub fn stream_url(s: &Session, id: &str, version: &str) -> String {
    let source = if version.is_empty() { String::new() } else { format!("&mediaSourceId={version}") };
    format!("{}/Videos/{id}/stream?static=true{source}", s.server_url)
}

/// Sottotitoli in file separati (quelli dentro il video li vede già mpv): (indirizzo, titolo, lingua).
/// Riguardano la prima versione del film: per un'altra serve prima `Item::choose`.
pub fn external_subtitles(s: &Session, item: &Item) -> Vec<(String, String, String)> {
    let Some(source) = item.media_sources.first() else { return Vec::new() };
    source
        .media_streams
        .iter()
        .filter(|m| m.kind == "Subtitle" && m.is_external)
        .map(|m| {
            // ASS/SSA restano come sono per non perdere gli stili; il resto lo converte il server in SRT.
            let format = m.codec.as_deref().filter(|c| matches!(*c, "ass" | "ssa")).unwrap_or("srt");
            let url = format!(
                "{}/Videos/{}/{}/Subtitles/{}/Stream.{format}",
                s.server_url, item.id, source.id, m.index
            );
            (url, m.display_title.clone().unwrap_or_default(), m.language.clone().unwrap_or_default())
        })
        .collect()
}

/// Avvisa il server di inizio (`""`), avanzamento (`"/Progress"`) o fine (`"/Stopped"`) della riproduzione.
pub fn report_playback(s: &Session, device_id: &str, id: &str, ticks: i64, event: &str) -> Result<(), String> {
    let path = format!("/Sessions/Playing{event}");
    let sent = http_client()?
        .post(format!("{}{path}", s.server_url))
        .header("Authorization", auth_header(device_id, Some(&s.token)))
        .json(&serde_json::json!({ "ItemId": id, "PositionTicks": ticks, "PlayMethod": "DirectPlay" }))
        .send();
    check(sent).map(|_| ())
}

/// Segna un film come visto o no e azzera il punto di ripresa. Con lo stesso `played` di prima
/// lo toglie solo da "Continua a guardare": data e numero di visioni restano.
pub fn set_watched(s: &Session, device_id: &str, id: &str, played: bool) -> Result<(), String> {
    let sent = http_client()?
        .post(format!("{}/Users/{}/Items/{id}/UserData", s.server_url, s.user_id))
        .header("Authorization", auth_header(device_id, Some(&s.token)))
        .json(&serde_json::json!({ "PlaybackPositionTicks": 0, "Played": played }))
        .send();
    check(sent).map(|_| ())
}

// --- Archiviazione nel Gestore credenziali di Windows ---

fn entry(name: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, name).ok()
}

/// Identificativo fisso di questo PC, creato al primo avvio.
pub fn device_id() -> String {
    if let Some(id) = entry("device_id").and_then(|e| e.get_password().ok()) {
        return id;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let id = format!("{:x}{:x}", nanos, std::process::id());
    if let Some(e) = entry("device_id") {
        let _ = e.set_password(&id);
    }
    id
}

pub fn save_session(session: &Session) -> Result<(), String> {
    let json = serde_json::to_string(session).map_err(|e| e.to_string())?;
    entry("session")
        .ok_or("Gestore credenziali non disponibile")?
        .set_password(&json)
        .map_err(|e| format!("Impossibile salvare la sessione: {e}"))
}

pub fn load_session() -> Option<Session> {
    let json = entry("session")?.get_password().ok()?;
    serde_json::from_str(&json).ok()
}

pub fn clear_session() {
    if let Some(e) = entry("session") {
        let _ = e.delete_credential();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    /// Server finto che risponde una volta e restituisce la richiesta ricevuta.
    fn fake_server(status: &str, body: &str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let handle = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = sock.read(&mut buf).unwrap();
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req).to_lowercase();
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .map(|v| v.trim().parse::<usize>().unwrap())
                        .unwrap_or(0);
                    if req.len() >= end + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            sock.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&req).into_owned()
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn normalizza_indirizzo() {
        assert_eq!(normalize_url(" 192.168.1.10:8096/ ").unwrap(), "http://192.168.1.10:8096");
        assert_eq!(normalize_url("https://media.casa").unwrap(), "https://media.casa");
        // un dominio senza protocollo: mai in chiaro
        assert_eq!(normalize_url("jellyfin.miodominio.it/").unwrap(), "https://jellyfin.miodominio.it");
        assert_eq!(normalize_url("miodominio.it/jellyfin").unwrap(), "https://miodominio.it/jellyfin");
        // in casa, con la porta o se lo chiede l'utente resta http
        for s in ["192.168.1.10", "nas", "nas.local", "miodominio.it:8096"] {
            assert_eq!(normalize_url(s).unwrap(), format!("http://{s}"));
        }
        assert_eq!(normalize_url("http://miodominio.it").unwrap(), "http://miodominio.it");
        assert!(normalize_url("   ").is_err());
        assert!(normalize_url("http://").is_err());
        // copiato dal browser
        for page in ["/web", "/web/", "/web/index.html", "/web/#/home.html", "/web/index.html#!/details?id=1&serverId=2", "/?a=b"] {
            assert_eq!(normalize_url(&format!("http://nas:8096{page}")).unwrap(), "http://nas:8096");
            assert_eq!(normalize_url(&format!("miodominio.it/jellyfin{page}")).unwrap(), "https://miodominio.it/jellyfin");
        }
        assert_eq!(normalize_url("http://web").unwrap(), "http://web");
        assert!(normalize_url("http:///web/#/home").is_err());
    }

    #[test]
    fn intestazione_con_token() {
        let h = auth_header("abc", Some("tok"));
        assert!(h.starts_with("MediaBrowser Client=\"Pellicola\""));
        assert!(h.contains("DeviceId=\"abc\""));
        assert!(h.ends_with("Token=\"tok\""));
        assert!(!auth_header("abc", None).contains("Token"));
    }

    #[test]
    fn login_riuscito() {
        let (url, server) = fake_server(
            "200 OK",
            r#"{"AccessToken":"tok123","User":{"Id":"u1","Name":"Paolo"},"ServerId":"s"}"#,
        );
        let s = login(&url, " Paolo ", "segreta", "dev1").unwrap();
        assert_eq!(
            s,
            Session { server_url: url, user_id: "u1".into(), user_name: "Paolo".into(), token: "tok123".into() }
        );
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /Users/AuthenticateByName"));
        assert!(req.contains("DeviceId=\"dev1\""));
        assert!(req.contains(r#""Username":"Paolo""#));
        assert!(req.contains(r#""Pw":"segreta""#));
    }

    #[test]
    fn login_password_errata() {
        let (url, server) = fake_server("401 Unauthorized", "");
        assert_eq!(login(&url, "Paolo", "x", "dev1").unwrap_err(), "Nome utente o password errati");
        server.join().unwrap();
    }

    fn sessione(url: String) -> Session {
        Session { server_url: url, user_id: "u1".into(), user_name: "Paolo".into(), token: "tok".into() }
    }

    #[test]
    fn elenco_film() {
        let (url, server) = fake_server(
            "200 OK",
            r#"{"Items":[{"Id":"m1","Name":"Alien","ProductionYear":1979,"RunTimeTicks":70000000000,
                "ImageTags":{"Primary":"5c1e"},"UserData":{"PlaybackPositionTicks":600000000}},{"Id":"m2","Name":"Senza dati"}],"TotalRecordCount":2}"#,
        );
        let film = movies(&sessione(url), "dev1").unwrap();
        assert_eq!(film.len(), 2);
        assert_eq!(film[0].production_year, Some(1979));
        assert_eq!(film[0].user_data, Some(UserData { playback_position_ticks: 600000000, played: false, last_played_date: None }));
        assert_eq!(film[0].image_tags.get("Primary").map(String::as_str), Some("5c1e"));
        assert_eq!(film[1].run_time_ticks, None);
        assert!(film[1].image_tags.is_empty());
        let req = server.join().unwrap();
        assert!(req.starts_with("GET /Users/u1/Items?IncludeItemTypes=Movie"));
        assert!(req.contains("CollapseBoxSetItems=false"));
        assert!(req.contains("Overview"));
        assert!(req.contains("Token=\"tok\""));
    }

    #[test]
    fn scheda_persona() {
        let (url, server) = fake_server(
            "200 OK",
            r#"{"Id":"p1","Name":"Brad Pitt","Overview":"Attore statunitense.","PremiereDate":"1963-12-17T23:00:00.0000000Z",
                "ProductionLocations":["Shawnee, Oklahoma, USA"],"ProviderIds":{"Imdb":"nm0000093"}}"#,
        );
        let p = person(&sessione(url), "dev1", "p1").unwrap();
        assert_eq!(p.name, "Brad Pitt");
        assert_eq!(p.premiere_date.as_deref(), Some("1963-12-17T23:00:00.0000000Z"));
        assert_eq!(p.end_date, None);
        assert_eq!(p.production_locations, ["Shawnee, Oklahoma, USA"]);
        assert_eq!(p.provider_ids.get("Imdb").map(String::as_str), Some("nm0000093"));
        assert!(server.join().unwrap().starts_with("GET /Users/u1/Items/p1 "));
    }

    #[test]
    fn persone_chieste_a_parte() {
        let body = r#"{"Items":[{"Id":"m1","Name":"Pulp Fiction","People":[{"Id":"p1","Name":"John Travolta","Type":"Actor"}]}]}"#;
        let (url, handle) = fake_server("200 OK", body);
        movies(&sessione(url), "dev1").unwrap();
        assert!(!handle.join().unwrap().contains("People"));
        let (url, handle) = fake_server("200 OK", body);
        assert_eq!(movies_with_people(&sessione(url), "dev1").unwrap()[0].people[0].name, "John Travolta");
        assert!(handle.join().unwrap().contains("Fields=OriginalTitle,Genres,People "));
    }

    #[test]
    fn film_della_persona() {
        let (url, server) = fake_server("200 OK", r#"{"Items":[{"Id":"m1","Name":"Fight Club"}],"TotalRecordCount":1}"#);
        let film = person_movies(&sessione(url), "dev1", "p1").unwrap();
        assert_eq!(film[0].name, "Fight Club");
        let req = server.join().unwrap();
        assert!(req.contains("PersonIds=p1&IncludeItemTypes=Movie"));
        assert!(req.contains("CollapseBoxSetItems=false"));
    }

    #[test]
    fn collezioni_e_loro_film() {
        let (url, server) = fake_server("200 OK", r#"{"Items":[{"Id":"c1","Name":"Matrix - Collezione","Type":"BoxSet"}]}"#);
        assert_eq!(collections(&sessione(url), "dev1").unwrap()[0].id, "c1");
        assert!(server.join().unwrap().contains("IncludeItemTypes=BoxSet"));

        let (url, server) = fake_server("200 OK", r#"{"Items":[{"Id":"m1","Name":"Matrix Reloaded"}]}"#);
        assert_eq!(collection_movies(&sessione(url), "dev1", "c1").unwrap()[0].id, "m1");
        let req = server.join().unwrap();
        assert!(req.contains("ParentId=c1&IncludeItemTypes=Movie"));
        assert!(req.contains("SortBy=PremiereDate"));
    }

    #[test]
    fn elenco_con_token_scaduto() {
        let (url, server) = fake_server("401 Unauthorized", "");
        assert!(movies(&sessione(url), "dev1").unwrap_err().contains("Sessione scaduta"));
        server.join().unwrap();
    }

    #[test]
    fn sottotitoli_esterni() {
        let item: Item = serde_json::from_str(
            r#"{"Id":"m1","Name":"Alien","MediaSources":[{"Id":"src1","MediaStreams":[
                {"Index":0,"Type":"Video","Codec":"hevc"},
                {"Index":2,"Type":"Subtitle","Codec":"subrip","IsExternal":false},
                {"Index":3,"Type":"Subtitle","Codec":"subrip","IsExternal":true,"DisplayTitle":"Ita","Language":"ita"},
                {"Index":4,"Type":"Subtitle","Codec":"ass","IsExternal":true}]}]}"#,
        )
        .unwrap();
        let subs = external_subtitles(&sessione("http://srv".into()), &item);
        assert_eq!(
            subs,
            vec![
                ("http://srv/Videos/m1/src1/Subtitles/3/Stream.srt".to_string(), "Ita".to_string(), "ita".to_string()),
                ("http://srv/Videos/m1/src1/Subtitles/4/Stream.ass".to_string(), String::new(), String::new()),
            ]
        );
    }

    #[test]
    fn versione_scelta() {
        let mut item: Item = serde_json::from_str(
            r#"{"Id":"m1","Name":"Alien","MediaSources":[{"Id":"v1","Name":"4K"},{"Id":"v2","Name":"1080p","MediaStreams":[
                {"Index":3,"Type":"Subtitle","Codec":"subrip","IsExternal":true}]}]}"#,
        )
        .unwrap();
        let s = sessione("http://srv".into());
        assert!(external_subtitles(&s, &item).is_empty());
        item.choose("v2");
        assert_eq!(external_subtitles(&s, &item)[0].0, "http://srv/Videos/m1/v2/Subtitles/3/Stream.srt");
        item.choose("non c'è");
        assert_eq!(item.media_sources[0].id, "v2");
        assert_eq!(stream_url(&s, "m1", "v2"), "http://srv/Videos/m1/stream?static=true&mediaSourceId=v2");
        assert_eq!(stream_url(&s, "m1", ""), "http://srv/Videos/m1/stream?static=true");
    }

    #[test]
    fn anteprime_della_barra() {
        let item: Item = serde_json::from_str(
            r#"{"Id":"m1","Name":"Alien","MediaSources":[{"Id":"v1"}],"Trickplay":{"v1":{
                "1280":{"Width":1280,"Height":720,"TileWidth":10,"TileHeight":10,"ThumbnailCount":250,"Interval":10000,"Bandwidth":1},
                "320":{"Width":320,"Height":180,"TileWidth":10,"TileHeight":10,"ThumbnailCount":250,"Interval":10000,"Bandwidth":1}}}}"#,
        )
        .unwrap();
        let t = item.previews().unwrap();
        assert_eq!(t.width, 320);
        assert_eq!(t.locate(0.0), Some((0, 0, 0)));
        assert_eq!(t.locate(129.9), Some((0, 640, 180)));
        assert_eq!(t.locate(1000.0), Some((1, 0, 0)));
        // oltre la fine: l'ultima
        assert_eq!(t.locate(9000.0), Some((2, 9 * 320, 4 * 180)));
        // dati senza senso: nessuna anteprima, non un errore
        assert_eq!(Trickplay { interval: 0, ..t.clone() }.locate(5.0), None);
        assert_eq!(Trickplay { tile_width: 0, ..t.clone() }.locate(5.0), None);
        assert_eq!(Trickplay { thumbnail_count: 0, ..t.clone() }.locate(5.0), None);
    }

    #[test]
    fn fine_riproduzione() {
        let (url, server) = fake_server("204 No Content", "");
        report_playback(&sessione(url), "dev1", "m1", 1234, "/Stopped").unwrap();
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /Sessions/Playing/Stopped"));
        assert!(req.contains(r#""ItemId":"m1""#));
        assert!(req.contains(r#""PositionTicks":1234"#));
    }

    #[test]
    fn segna_visto_e_azzera_ripresa() {
        let (url, server) = fake_server("200 OK", "{}");
        set_watched(&sessione(url), "dev1", "m1", true).unwrap();
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /Users/u1/Items/m1/UserData"));
        assert!(req.contains(r#""PlaybackPositionTicks":0"#));
        assert!(req.contains(r#""Played":true"#));

        let (url, server) = fake_server("403 Forbidden", "");
        assert!(set_watched(&sessione(url), "dev1", "m1", false).unwrap_err().contains("403"));
        server.join().unwrap();
    }

    #[test]
    fn server_spento_senza_indirizzo_nel_messaggio() {
        // porta appena liberata: nessuno risponde
        let addr = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let s = sessione(format!("http://{addr}"));
        assert_eq!(set_watched(&s, "dev1", "m1", true).unwrap_err(), "Server non raggiungibile");
    }

    #[test]
    fn risposta_non_valida_in_italiano() {
        let (url, server) = fake_server("200 OK", "<html>");
        assert_eq!(movies(&sessione(url), "dev1").unwrap_err(), "Risposta del server non valida");
        server.join().unwrap();
    }

    #[test]
    fn login_senza_utente() {
        assert!(login("http://localhost", "  ", "x", "dev1").is_err());
    }
}




