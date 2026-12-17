//! Testi della scheda del film, ricavati dai dati di Jellyfin.

use crate::jellyfin::{Item, MediaStream, TICKS_PER_SEC};

/// "2 h 19 min"; vuoto se la durata non è nota.
pub fn duration(ticks: Option<i64>) -> String {
    let mins = (ticks.unwrap_or(0) as f64 / TICKS_PER_SEC / 60.0).round() as i64;
    match (mins / 60, mins % 60) {
        (0, 0) => String::new(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// "1:37:15" o "12:05".
pub fn clock(secs: f64) -> String {
    let s = secs as i64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Divieto senza il prefisso italiano: "IT-VM14" -> "VM14", "IT-T" -> "Per tutti". Gli altri
/// ("PG-13", "DE-16") restano interi: "PG" e "NC" non si distinguono da un codice paese.
pub fn certification(rating: Option<&str>) -> String {
    let r = rating.unwrap_or("");
    match r.strip_prefix("IT-").unwrap_or(r) {
        "T" => "Per tutti".into(),
        other => other.into(),
    }
}

pub fn language(code: Option<&str>) -> String {
    let name = match code.unwrap_or("") {
        "ita" | "it" => "Italiano",
        "eng" | "en" => "Inglese",
        "fra" | "fre" | "fr" => "Francese",
        "deu" | "ger" | "de" => "Tedesco",
        "spa" | "es" => "Spagnolo",
        "jpn" | "ja" => "Giapponese",
        "kor" | "ko" => "Coreano",
        "zho" | "chi" | "zh" => "Cinese",
        "rus" | "ru" => "Russo",
        "" | "und" => "Lingua non indicata",
        other => return other.to_uppercase(),
    };
    name.into()
}

fn video(m: &MediaStream) -> String {
    let resolution = match m.width.unwrap_or(0) {
        w if w >= 3800 => "4K".to_string(),
        w if w >= 1900 => "1080p".into(),
        w if w >= 1260 => "720p".into(),
        _ => format!("{}p", m.height.unwrap_or(0)),
    };
    let codec = match m.codec.as_deref().unwrap_or("") {
        "hevc" | "h265" => "HEVC".to_string(),
        "h264" | "avc" => "H.264".into(),
        other => other.to_uppercase(),
    };
    let range = match m.video_range_type.as_deref().unwrap_or("") {
        r if r.starts_with("DOVI") => "Dolby Vision",
        "HDR10" => "HDR10",
        "HDR10Plus" => "HDR10+",
        "HLG" => "HLG",
        _ => "",
    };
    [resolution.as_str(), codec.as_str(), range].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

fn audio(m: &MediaStream) -> String {
    let codec = match m.codec.as_deref().unwrap_or("").to_lowercase().as_str() {
        "ac3" => "Dolby Digital".to_string(),
        "eac3" => "Dolby Digital+".into(),
        "truehd" => "Dolby TrueHD".into(),
        other => other.to_uppercase(),
    };
    let layout = match m.channel_layout.as_deref().unwrap_or("") {
        "mono" => "Mono".to_string(),
        "stereo" => "Stereo".into(),
        // "5.1(side)" -> "5.1"
        other => other.split('(').next().unwrap_or("").into(),
    };
    format!("{} · {codec} {layout}", language(m.language.as_deref())).trim_end().to_string()
}

/// Righe (voce, valore) della scheda tecnica; le voci senza dati non compaiono.
pub fn facts(item: &Item) -> Vec<(String, String)> {
    let people = |kind: &str, max: usize| {
        item.people.iter().filter(|p| p.kind == kind).take(max).map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
    };
    let mut rows = vec![
        ("Regia", people("Director", 3)),
        ("Sceneggiatura", people("Writer", 3)),
        ("Cast", people("Actor", 6)),
        ("Studio", item.studios.iter().take(2).map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")),
    ];
    if let Some(src) = item.media_sources.first() {
        let streams = |kind: &'static str| src.media_streams.iter().filter(move |m| m.kind == kind);
        rows.push(("Video", streams("Video").next().map(video).unwrap_or_default()));
        rows.push(("Audio", streams("Audio").map(audio).collect::<Vec<_>>().join("\n")));
        let mut langs: Vec<String> = Vec::new();
        for l in streams("Subtitle").map(|m| language(m.language.as_deref())) {
            if !langs.contains(&l) {
                langs.push(l);
            }
        }
        rows.push(("Sottotitoli", langs.join(", ")));
        let size = src.size.map(|b| format!("{:.1} GB", b as f64 / 1e9).replace('.', ",")).unwrap_or_default();
        let container = src.container.as_deref().unwrap_or("").to_uppercase();
        rows.push(("File", [container, size].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")));
    }
    rows.into_iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.to_string(), v)).collect()
}

/// Trailer da aprire nel browser: prima quello italiano, poi il primo disponibile (di solito
/// in inglese), altrimenti una ricerca su YouTube. Il secondo valore è true per la ricerca.
pub fn trailer(item: &Item) -> (String, bool) {
    // shortcut: la lingua si capisce solo dal titolo del video ("ita", "italiano"); se sbaglia si apre quello originale
    let italian = |name: &str| {
        name.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w == "ita" || w.starts_with("italian"))
    };
    let found = item
        .remote_trailers
        .iter()
        .find(|t| t.name.as_deref().is_some_and(italian))
        .or(item.remote_trailers.first());
    match found {
        Some(t) => (t.url.clone(), false),
        None => {
            let year = item.production_year.map(|y| y.to_string()).unwrap_or_default();
            let query = format!("{} {year} trailer italiano", item.name);
            let url = reqwest::Url::parse_with_params("https://www.youtube.com/results", [("search_query", query)])
                .map(|u| u.to_string())
                .unwrap_or_default();
            (url, true)
        }
    }
}

/// Minuscole e senza accenti, così "citta" trova "Città" e "RAGAZZO" trova "ragazzo".
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Testo in cui cercare: titolo, titolo originale, generi, regia, sceneggiatura e attori.
pub fn search_key(item: &Item) -> String {
    // Spesso Jellyfin non ha il regista (sul server di casa mai) ma ha lo sceneggiatore, che per
    // molti autori è la stessa persona: così "tarantino" trova i suoi film. I produttori no.
    let people = item
        .people
        .iter()
        .filter(|p| matches!(p.kind.as_str(), "Director" | "Writer" | "Actor" | "GuestStar"))
        .map(|p| p.name.as_str());
    let parts: Vec<&str> = [item.name.as_str(), item.original_title.as_deref().unwrap_or("")]
        .into_iter()
        .chain(item.genres.iter().map(String::as_str))
        .chain(people)
        .collect();
    fold(&parts.join(" "))
}

/// Ogni parola cercata deve comparire: "tarantino guerra" trova i film di guerra di Tarantino.
pub fn matches(key: &str, query: &str) -> bool {
    fold(query).split_whitespace().all(|w| key.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(json: &str) -> Item {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn durata_e_orario() {
        assert_eq!(duration(Some(83670260000)), "2 h 19 min");
        assert_eq!(duration(Some(36_000_000_000)), "1 h");
        assert_eq!(duration(Some(27_000_000_000)), "45 min");
        assert_eq!(duration(None), "");
        assert_eq!(clock(5835.9), "1:37:15");
        assert_eq!(clock(725.0), "12:05");
    }

    #[test]
    fn divieto() {
        assert_eq!(certification(Some("IT-VM14")), "VM14");
        assert_eq!(certification(Some("IT-T")), "Per tutti");
        assert_eq!(certification(Some("PG-13")), "PG-13");
        assert_eq!(certification(None), "");
    }

    #[test]
    fn scheda_tecnica() {
        let item = film(
            r#"{"Id":"k","Name":"Kill Bill: Volume 2",
            "People":[{"Name":"Uma Thurman","Type":"Actor"},{"Name":"Quentin Tarantino","Type":"Director"}],
            "Studios":[{"Name":"Miramax"}],
            "MediaSources":[{"Id":"s","Container":"mkv","Size":4823169528,"MediaStreams":[
              {"Index":0,"Type":"Video","Codec":"hevc","Width":3840,"Height":1600,"VideoRangeType":"DOVIWithHDR10"},
              {"Index":1,"Type":"Audio","Codec":"ac3","Language":"ita","ChannelLayout":"5.1"},
              {"Index":2,"Type":"Audio","Codec":"dts","Language":"eng","ChannelLayout":"5.1(side)"},
              {"Index":3,"Type":"Subtitle","Codec":"subrip","Language":"ita"},
              {"Index":4,"Type":"Subtitle","Codec":"PGSSUB","Language":"ita"},
              {"Index":5,"Type":"Subtitle","Codec":"subrip","Language":"eng"}]}]}"#,
        );
        let rows = facts(&item);
        let get = |k: &str| rows.iter().find(|(l, _)| l == k).map(|(_, v)| v.as_str());
        assert_eq!(get("Regia"), Some("Quentin Tarantino"));
        assert_eq!(get("Cast"), Some("Uma Thurman"));
        assert_eq!(get("Sceneggiatura"), None);
        assert_eq!(get("Video"), Some("4K · HEVC · Dolby Vision"));
        assert_eq!(get("Audio"), Some("Italiano · Dolby Digital 5.1\nInglese · DTS 5.1"));
        assert_eq!(get("Sottotitoli"), Some("Italiano, Inglese"));
        assert_eq!(get("File"), Some("MKV · 4,8 GB"));
    }

    #[test]
    fn scelta_del_trailer() {
        let ita = film(
            r#"{"Id":"m","Name":"Memento","RemoteTrailers":[
              {"Name":"MEMENTO TRAILER","Url":"https://www.youtube.com/watch?v=en"},
              {"Name":"Memento (2000) - Trailer ITALIANO","Url":"https://www.youtube.com/watch?v=it"}]}"#,
        );
        assert_eq!(trailer(&ita), ("https://www.youtube.com/watch?v=it".into(), false));

        let solo_inglese = film(r#"{"Id":"m","Name":"X","RemoteTrailers":[{"Name":"Official Trailer","Url":"https://y/en"}]}"#);
        assert_eq!(trailer(&solo_inglese), ("https://y/en".into(), false));

        // "Italian" vale, "Capitano" non deve far scattare "ita"
        let parola = film(r#"{"Id":"m","Name":"X","RemoteTrailers":[{"Name":"Capitano","Url":"https://y/1"},{"Name":"Original Italian Trailer","Url":"https://y/2"}]}"#);
        assert_eq!(trailer(&parola).0, "https://y/2");

        let nessuno = film(r#"{"Id":"m","Name":"Fight Club","ProductionYear":1999}"#);
        let (url, ricerca) = trailer(&nessuno);
        assert!(ricerca);
        assert_eq!(url, "https://www.youtube.com/results?search_query=Fight+Club+1999+trailer+italiano");
    }

    #[test]
    fn ricerca() {
        let it = film(
            r#"{"Id": "1", "Name": "La città incantata", "OriginalTitle": "Sen to Chihiro no kamikakushi",
                "Genres": ["Animazione", "Fantasy"],
                "People": [{"Name": "Hayao Miyazaki", "Type": "Director"}, {"Name": "Rumi Hiiragi", "Type": "Actor"},
                           {"Name": "Toshio Suzuki", "Type": "Producer"}]}"#,
        );
        let key = search_key(&it);
        assert!(matches(&key, ""));
        assert!(matches(&key, "CITTA"));
        assert!(matches(&key, "chihiro"));
        assert!(matches(&key, "animazione"));
        assert!(matches(&key, "miyazaki fantasy"));
        assert!(!matches(&key, "miyazaki guerra"));
        assert!(matches(&key, "hiiragi"));
        // i produttori non contano
        assert!(!matches(&key, "suzuki"));

        // regista assente, come sul server di casa: si trova dallo sceneggiatore
        let senza_regia = film(
            r#"{"Id": "2", "Name": "Pulp Fiction", "Genres": ["Thriller", "Crime"],
                "People": [{"Name": "John Travolta", "Type": "Actor"}, {"Name": "Quentin Tarantino", "Type": "Writer"}]}"#,
        );
        assert!(matches(&search_key(&senza_regia), "tarantino crime"));
        assert!(matches(&search_key(&senza_regia), "travolta"));
    }
}
