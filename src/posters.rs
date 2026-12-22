//! Locandine: cache su disco (un file JPEG per film, così si scaricano una volta sola) e colore dominante.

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

/// Colore dominante di un'immagine RGB: tonalità (0-360) e saturazione (0-1). `None` se è quasi tutta grigia.
pub fn tint(rgb: &[u8]) -> Option<(f32, f32)> {
    // 36 spicchi da 10°: quanto pesa ognuno e la sua saturazione; i pixel più colorati contano di più
    let mut slices = [(0f32, 0f32); 36];
    for p in rgb.as_chunks::<3>().0 {
        let [r, g, b] = p.map(|c| c as f32 / 255.0);
        let max = r.max(g).max(b);
        let chroma = max - r.min(g).min(b);
        if chroma < 0.12 {
            continue;
        }
        let sixth = if max == r { (g - b) / chroma } else if max == g { (b - r) / chroma + 2.0 } else { (r - g) / chroma + 4.0 };
        let slice = &mut slices[(sixth.rem_euclid(6.0) * 6.0) as usize % 36];
        slice.0 += chroma;
        slice.1 += chroma * chroma / max;
    }
    // con i vicini, così un colore a cavallo di due spicchi non si divide
    let around = |i: usize| [slices[(i + 35) % 36], slices[i], slices[(i + 1) % 36]];
    let weight = |i: usize| around(i).iter().map(|s| s.0).sum::<f32>();
    let best = (0..36).max_by(|&a, &b| weight(a).total_cmp(&weight(b)))?;
    if weight(best) < 0.02 * (rgb.len() / 3) as f32 || rgb.is_empty() {
        return None;
    }
    let saturation = around(best).iter().map(|s| s.1).sum::<f32>() / weight(best);
    // la scheda usa il colore scurito, e il giallo scuro sembra verde oliva: va verso l'arancio
    let hue = match best as f32 * 10.0 + 5.0 {
        h if (35.0..60.0).contains(&h) => 35.0 + (h - 35.0) * 0.3,
        h if (60.0..90.0).contains(&h) => 42.5 + (h - 60.0) * 47.5 / 30.0,
        h => h,
    };
    Some((hue, saturation.clamp(0.35, 0.85)))
}

/// Logo di un titolo senza i bordi vuoti. `None` se sul banner scuro non si leggerebbe, o se è un disegno
/// più alto che largo (di solito senza il titolo): lì resta il titolo scritto.
pub fn logo(img: image::RgbaImage) -> Option<image::RgbaImage> {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    let (mut full, mut bright) = (0u32, 0u32);
    for (x, y, p) in img.enumerate_pixels().filter(|(_, _, p)| p[3] > 127) {
        (left, top, right, bottom) = (left.min(x), top.min(y), right.max(x), bottom.max(y));
        full += 1;
        bright += (p[0].max(p[1]).max(p[2]) >= 110) as u32;
    }
    // metà basta: molti loghi hanno ombre e contorni neri
    if full == 0 || bright * 2 < full || bottom - top > right - left {
        return None;
    }
    Some(image::imageops::crop_imm(&img, left, top, right - left + 1, bottom - top + 1).to_image())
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
    fn colore_dominante() {
        let image = |parts: &[([u8; 3], usize)]| parts.iter().flat_map(|(c, n)| c.repeat(*n)).collect::<Vec<u8>>();
        // vince il colore, non il bianco che occupa più spazio
        let (hue, saturation) = tint(&image(&[([255, 255, 255], 70), ([243, 154, 18], 25), ([20, 40, 200], 5)])).unwrap();
        assert!((30.0..=45.0).contains(&hue) && saturation == 0.85, "{hue} {saturation}");
        // il rosso sta a cavallo dello zero
        let (hue, _) = tint(&image(&[([200, 10, 20], 1), ([200, 20, 10], 1)])).unwrap();
        assert!(!(20.0..=340.0).contains(&hue), "{hue}");
        assert_eq!(tint(&image(&[([120, 122, 125], 99), ([250, 0, 0], 1)])), None);
        assert_eq!(tint(&[]), None);
    }

    #[test]
    fn logo_leggibile() {
        // riquadro colorato dentro un'immagine trasparente di 40x20
        let image = |w: u32, h: u32, color: [u8; 3]| {
            image::RgbaImage::from_fn(40, 20, |x, y| {
                let inside = (5..5 + w).contains(&x) && (2..2 + h).contains(&y);
                image::Rgba([color[0], color[1], color[2], if inside { 255 } else { 0 }])
            })
        };
        assert_eq!(logo(image(30, 10, [255, 255, 255])).map(|i| i.dimensions()), Some((30, 10)));
        // il rosso scuro si legge, il grigio scuro no
        assert!(logo(image(30, 10, [150, 20, 20])).is_some());
        assert!(logo(image(30, 10, [70, 75, 80])).is_none());
        assert!(logo(image(5, 15, [255, 255, 255])).is_none());
        assert!(logo(image(0, 0, [255, 255, 255])).is_none());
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
