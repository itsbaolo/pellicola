//! Cache su disco delle locandine: un file JPEG per film, così si scaricano una volta sola.

use std::path::{Path, PathBuf};

/// Larghezza chiesta al server: basta per le card fino a uno schermo al 125%.
pub const WIDTH: u32 = 240;

/// Cartella dei dati dell'app su questo PC.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("pellicola")
}

pub fn dir() -> PathBuf {
    data_dir().join("img").join(WIDTH.to_string())
}

/// Il tag cambia quando cambia l'immagine sul server: con il tag nel nome la cache non invecchia.
/// Id e tag arrivano dal server: solo lettere, cifre e trattini, per non uscire dalla cartella.
fn path(dir: &Path, id: &str, tag: &str) -> Option<PathBuf> {
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (ok(id) && ok(tag)).then(|| dir.join(format!("{id}-{tag}.jpg")))
}

/// Locandina decodificata: dal disco se c'è (e si legge), altrimenti da `download`, salvandola.
pub fn load<T>(
    dir: &Path,
    id: &str,
    tag: &str,
    download: impl FnOnce() -> Option<Vec<u8>>,
    decode: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    // shortcut: i file con un tag vecchio restano (circa 20 KB l'uno), da ripulire se la cartella cresce troppo
    let file = path(dir, id, tag);
    if let Some(img) = file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|b| decode(&b)) {
        return Some(img);
    }
    let bytes = download()?;
    let img = decode(&bytes)?;
    if let Some(f) = file {
        // Senza cache (disco pieno, permessi) la locandina si vede lo stesso.
        let _ = save(&f, &bytes);
    }
    Some(img)
}

/// Scrive a parte e poi rinomina: una chiusura a metà non lascia file troncati.
pub fn save(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nomi_pericolosi_rifiutati() {
        let dir = Path::new("c");
        assert_eq!(path(dir, "ab-1", "9f"), Some(dir.join("ab-1-9f.jpg")));
        for (id, tag) in [("", "t"), ("a", ""), ("../a", "t"), ("a", r"..\t"), ("C:", "t")] {
            assert_eq!(path(dir, id, tag), None, "{id} {tag}");
        }
    }

    #[test]
    fn scarica_una_volta_sola() {
        let dir = std::env::temp_dir().join(format!("pellicola-test-{}", std::process::id()));
        // "decodifica": valido se comincia con J
        let decode = |b: &[u8]| b.starts_with(b"J").then(|| b.to_vec());
        let never = || -> Option<Vec<u8>> { panic!("non doveva scaricare") };

        assert_eq!(load(&dir, "m1", "t1", || None, decode), None);
        // una risposta che non è un'immagine non finisce nella cache
        assert_eq!(load(&dir, "m1", "t1", || Some(b"errore".to_vec()), decode), None);
        assert_eq!(load(&dir, "m1", "t1", || Some(b"J1".to_vec()), decode), Some(b"J1".to_vec()));
        assert_eq!(load(&dir, "m1", "t1", never, decode), Some(b"J1".to_vec()));
        // tag nuovo: immagine cambiata sul server
        assert_eq!(load(&dir, "m1", "t2", || Some(b"J2".to_vec()), decode), Some(b"J2".to_vec()));
        // file rovinato: si riscarica
        std::fs::write(dir.join("m1-t1.jpg"), b"xx").unwrap();
        assert_eq!(load(&dir, "m1", "t1", || Some(b"J3".to_vec()), decode), Some(b"J3".to_vec()));
        assert_eq!(load(&dir, "m1", "t1", never, decode), Some(b"J3".to_vec()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
