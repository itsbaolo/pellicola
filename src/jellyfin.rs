//! Accesso alle API REST di un server Jellyfin.

use serde::{Deserialize, Serialize};
use std::time::Duration;

const CLIENT_NAME: &str = "Media Client";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const KEYRING_SERVICE: &str = "media_client";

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

/// Pulisce l'indirizzo inserito: aggiunge http:// se manca e toglie la / finale.
pub fn normalize_url(input: &str) -> Result<String, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("Inserisci l'indirizzo del server".into());
    }
    let (scheme, rest) = s.split_once("://").unwrap_or(("http", s));
    let rest = rest.trim_end_matches('/');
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

fn http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Errore interno: {e}"))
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
        .map_err(|e| format!("Server non raggiungibile: {e}"))?;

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
        assert!(normalize_url("   ").is_err());
        assert!(normalize_url("http://").is_err());
    }

    #[test]
    fn intestazione_con_token() {
        let h = auth_header("abc", Some("tok"));
        assert!(h.starts_with("MediaBrowser Client=\"Media Client\""));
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

    #[test]
    fn login_senza_utente() {
        assert!(login("http://localhost", "  ", "x", "dev1").is_err());
    }
}
