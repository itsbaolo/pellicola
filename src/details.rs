//! Testi della scheda del film e del profilo delle persone, ricavati dai dati di Jellyfin.

use crate::jellyfin::{Item, MediaSource, MediaStream, Person, PersonDetails, TICKS_PER_SEC};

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
    // "pt-BR" -> "pt"
    let name = match code.unwrap_or("").split('-').next().unwrap_or("") {
        "ita" | "it" => "Italiano",
        "eng" | "en" => "Inglese",
        "fra" | "fre" | "fr" => "Francese",
        "deu" | "ger" | "de" => "Tedesco",
        "spa" | "es" => "Spagnolo",
        "jpn" | "ja" => "Giapponese",
        "kor" | "ko" => "Coreano",
        "zho" | "chi" | "zh" => "Cinese",
        "rus" | "ru" => "Russo",
        "por" | "pt" => "Portoghese",
        "nld" | "dut" | "nl" => "Olandese",
        "swe" | "sv" => "Svedese",
        "nor" | "nob" | "no" | "nb" => "Norvegese",
        "dan" | "da" => "Danese",
        "fin" | "fi" => "Finlandese",
        "pol" | "pl" => "Polacco",
        "ces" | "cze" | "cs" => "Ceco",
        "hun" | "hu" => "Ungherese",
        "ron" | "rum" | "ro" => "Rumeno",
        "bel" | "be" => "Bielorusso",
        "kaz" | "kk" => "Kazako",
        "aze" | "az" => "Azero",
        "ara" | "ar" => "Arabo",
        "heb" | "he" => "Ebraico",
        "tha" | "th" => "Tailandese",
        "" | "und" => "Lingua non indicata",
        other => return other.to_uppercase(),
    };
    name.into()
}

/// Basta una delle due misure: i film larghi sono più bassi, quelli quasi quadrati più stretti.
fn resolution(m: &MediaStream) -> String {
    match (m.width.unwrap_or(0), m.height.unwrap_or(0)) {
        (w, h) if w >= 3800 || h >= 2000 => "4K".into(),
        (w, h) if w >= 1900 || h >= 1000 => "1080p".into(),
        (w, h) if w >= 1260 || h >= 700 => "720p".into(),
        (_, h) => format!("{h}p"),
    }
}

/// "Dolby Vision", "HDR10"; vuoto se il video è normale.
fn range(m: &MediaStream) -> &'static str {
    match m.video_range_type.as_deref().unwrap_or("") {
        r if r.starts_with("DOVI") => "Dolby Vision",
        "HDR10" => "HDR10",
        "HDR10Plus" => "HDR10+",
        "HLG" => "HLG",
        _ => "",
    }
}

fn video(m: &MediaStream) -> String {
    let codec = match m.codec.as_deref().unwrap_or("") {
        "hevc" | "h265" => "HEVC".to_string(),
        "h264" | "avc" => "H.264".into(),
        other => other.to_uppercase(),
    };
    [resolution(m).as_str(), codec.as_str(), range(m)].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

/// "4K · HEVC · Dolby Vision · 3840 × 1608"
pub fn picture(item: &Item) -> String {
    let streams = item.media_sources.first().map(|s| s.media_streams.as_slice()).unwrap_or_default();
    let Some(m) = streams.iter().find(|m| m.kind == "Video") else { return String::new() };
    match (m.width, m.height) {
        (Some(w), Some(h)) => format!("{} · {w} × {h}", video(m)),
        _ => video(m),
    }
}

/// "Italiano · Dolby Digital 5.1"
pub fn audio(lang: Option<&str>, codec: &str, layout: &str) -> String {
    let codec = match codec.to_lowercase().as_str() {
        "ac3" => "Dolby Digital".to_string(),
        "eac3" => "Dolby Digital+".into(),
        "truehd" => "Dolby TrueHD".into(),
        other => other.to_uppercase(),
    };
    let layout = match layout {
        "mono" => "Mono".to_string(),
        "stereo" => "Stereo".into(),
        // "5.1(side)" -> "5.1"
        other => other.split('(').next().unwrap_or("").into(),
    };
    format!("{} · {codec} {layout}", language(lang)).trim_end().to_string()
}

/// "4,8 GB"
fn size(src: &MediaSource) -> String {
    src.size.map(|b| format!("{:.1} GB", b as f64 / 1e9).replace('.', ",")).unwrap_or_default()
}

/// Nome di una versione tra cui scegliere: "Director's Cut  ·  1080p · H.264  ·  12,3 GB".
pub fn version(src: &MediaSource) -> String {
    let picture = src.media_streams.iter().find(|m| m.kind == "Video").map(video).unwrap_or_default();
    let parts = [src.name.clone().unwrap_or_default(), picture, size(src)];
    parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ·  ")
}

/// In breve, per la testata della scheda: ("4K", "Dolby Vision · 2 lingue"). Con una lingua sola c'è il suo nome.
pub fn quality(src: &MediaSource) -> (String, String) {
    let Some(m) = src.media_streams.iter().find(|m| m.kind == "Video") else { return Default::default() };
    let mut languages: Vec<String> = Vec::new();
    for l in src.media_streams.iter().filter(|m| m.kind == "Audio").map(|m| language(m.language.as_deref())) {
        if l != language(None) && !languages.contains(&l) {
            languages.push(l);
        }
    }
    let spoken = if languages.len() > 1 { format!("{} lingue", languages.len()) } else { languages.pop().unwrap_or_default() };
    let note = [range(m), spoken.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    // il riquadro ha sempre una voce sotto
    (resolution(m), if note.is_empty() { "Video".into() } else { note })
}

/// Righe (voce, valore) della scheda tecnica, per la versione numero `source`; le voci senza dati non compaiono.
pub fn facts(item: &Item, source: usize) -> Vec<(String, String)> {
    let people = |kind: &str, max: usize| {
        item.people.iter().filter(|p| p.kind == kind).take(max).map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
    };
    let mut rows = vec![
        ("Regia", people("Director", 3)),
        ("Sceneggiatura", people("Writer", 3)),
        ("Cast", people("Actor", 6)),
        ("Studio", item.studios.iter().take(2).map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")),
    ];
    if let Some(src) = item.media_sources.get(source) {
        let streams = |kind: &'static str| src.media_streams.iter().filter(move |m| m.kind == kind);
        rows.push(("Video", streams("Video").next().map(video).unwrap_or_default()));
        let audio = |m: &MediaStream| {
            let text = |s: &Option<String>| s.clone().unwrap_or_default();
            audio(m.language.as_deref(), &text(&m.codec), &text(&m.channel_layout))
        };
        rows.push(("Audio", streams("Audio").map(audio).collect::<Vec<_>>().join("\n")));
        let mut langs: Vec<String> = Vec::new();
        for l in streams("Subtitle").map(|m| language(m.language.as_deref())) {
            if !langs.contains(&l) {
                langs.push(l);
            }
        }
        rows.push(("Sottotitoli", langs.join(", ")));
        let container = src.container.as_deref().unwrap_or("").to_uppercase();
        rows.push(("File", [container, size(src)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")));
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

/// Minuscole e senza accenti, così "citta" trova "Città", "RAGAZZO" trova "ragazzo" e "l'eterna" trova "L’eterna".
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' | 'ő' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ñ' | 'ń' | 'ň' => 'n',
            'ç' | 'ć' | 'č' => 'c',
            'ś' | 'š' | 'ş' | 'ș' => 's',
            'ź' | 'ż' | 'ž' => 'z',
            'ď' | 'đ' => 'd',
            'ť' | 'ţ' | 'ț' => 't',
            'ł' => 'l',
            'ř' => 'r',
            'ğ' => 'g',
            '‘' | '’' => '\'',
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

// --- Profilo di attori, sceneggiatori e registi ---

/// Data (anno, mese, giorno).
pub type Date = (i32, u32, u32);

const MONTHS: [&str; 12] = [
    "gennaio", "febbraio", "marzo", "aprile", "maggio", "giugno", "luglio", "agosto", "settembre", "ottobre", "novembre",
    "dicembre",
];

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Giorno da una data di Jellyfin. Le date di nascita sono la mezzanotte locale scritta in UTC
/// ("1963-12-17T23:00:00Z" è il 18 dicembre in Italia): dal pomeriggio in poi vale il giorno dopo.
pub fn day(iso: &str) -> Option<Date> {
    let num = |range: std::ops::Range<usize>| iso.get(range)?.parse::<u32>().ok();
    let (y, m, d) = (num(0..4)? as i32, num(5..7)?, num(8..10)?);
    if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return None;
    }
    Some(match num(11..13) {
        Some(h) if h >= 12 && d == days_in_month(y, m) && m == 12 => (y + 1, 1, 1),
        Some(h) if h >= 12 && d == days_in_month(y, m) => (y, m + 1, 1),
        Some(h) if h >= 12 => (y, m, d + 1),
        _ => (y, m, d),
    })
}

/// Oggi (UTC), senza dipendenze per le date: algoritmo "civil from days" di H. Hinnant.
pub fn today() -> Date {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400) as i32 + i32::from(m <= 2);
    (y, m, d)
}

/// Anni compiuti alla data `on`.
pub fn age(born: Date, on: Date) -> i32 {
    on.0 - born.0 - i32::from((on.1, on.2) < (born.1, born.2))
}

/// "18 dicembre 1963"
pub fn long_date((y, m, d): Date) -> String {
    format!("{d} {} {y}", MONTHS[m as usize - 1])
}

/// Riquadro del profilo: età e, sotto, le date ("62 anni", "18 dicembre 1963").
pub fn life(p: &PersonDetails, today: Date) -> (String, String) {
    let born = p.premiere_date.as_deref().and_then(day);
    let died = p.end_date.as_deref().and_then(day);
    match (born, died) {
        (Some(b), Some(d)) => (format!("{} anni", age(b, d)), format!("{} – {}", long_date(b), long_date(d))),
        (Some(b), None) => (format!("{} anni", age(b, today)), long_date(b)),
        (None, Some(d)) => (long_date(d), "Morte".into()),
        (None, None) => Default::default(),
    }
}

/// Nome dell'attività per un tipo di Jellyfin. Si usa l'attività e non "attore/attrice"
/// perché Jellyfin non dice il genere.
fn activity(kind: &str) -> Option<&'static str> {
    match kind {
        "Director" => Some("Regia"),
        "Writer" => Some("Sceneggiatura"),
        "Actor" | "GuestStar" => Some("Recitazione"),
        "Producer" => Some("Produzione"),
        _ => None,
    }
}

/// "Regia · Sceneggiatura · Recitazione", senza ripetizioni e in quest'ordine.
pub fn roles<'a>(kinds: impl IntoIterator<Item = &'a str>) -> String {
    let found: Vec<&str> = kinds.into_iter().filter_map(activity).collect();
    ["Regia", "Sceneggiatura", "Recitazione", "Produzione"]
        .into_iter()
        .filter(|a| found.contains(a))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Cosa fa la persona in un film: il personaggio per chi recita, altrimenti l'attività.
pub fn credit(p: &Person) -> String {
    match p.role.as_deref().filter(|r| !r.is_empty()) {
        Some(role) if p.kind == "Actor" || p.kind == "GuestStar" => role.into(),
        _ => activity(&p.kind).unwrap_or("").into(),
    }
}

/// Pagina Wikipedia: dall'identificativo IMDb tramite Wikidata (italiana, se no inglese),
/// altrimenti una ricerca per nome su Wikipedia in italiano.
pub fn wikipedia(p: &PersonDetails) -> String {
    let url = match p.provider_ids.get("Imdb").filter(|id| id.starts_with("nm")) {
        Some(imdb) => reqwest::Url::parse_with_params(
            &format!("https://hub.toolforge.org/P345:{imdb}"),
            [("site", "wikipedia"), ("lang", "it,en")],
        ),
        None => reqwest::Url::parse_with_params("https://it.wikipedia.org/w/index.php", [("search", p.name.as_str())]),
    };
    url.map(|u| u.to_string()).unwrap_or_default()
}

/// Collezione del server, con gli indici dei suoi film dentro l'elenco della libreria.
pub struct Collection {
    pub info: Item,
    pub films: Vec<usize>,
}

/// Collezione da mostrare, senza " - Collezione" nel nome. Con meno di due film in libreria: niente.
pub fn collection(mut info: Item, films: &[Item], library: &[Item]) -> Option<Collection> {
    let films: Vec<usize> = films.iter().filter_map(|f| library.iter().position(|it| it.id == f.id)).collect();
    if let Some(name) = info.name.strip_suffix(" - Collezione") {
        info.name = name.into();
    }
    (films.len() >= 2).then_some(Collection { info, films })
}

/// Riga con i 10 film più votati, visti compresi: la home la mostra con i numeri grandi.
pub const TOP: &str = "Top 10";

/// Righe della home come (titolo, indici dentro `items`), nell'ordine:
/// Continua a guardare, Top 10, Consigliati (i più votati tra i non visti, senza quelli della Top 10), Aggiunti di recente, Ultime uscite,
/// Non ancora visti. Righe vuote omesse. I generi stanno nel menu in alto (`genres`).
pub fn home_rows(items: &[Item]) -> Vec<(String, Vec<usize>)> {
    let all = 0..items.len();
    let started = |i: usize| items[i].user_data.as_ref().is_some_and(|u| u.playback_position_ticks > 0);
    let newest = |key: &dyn Fn(&Item) -> Option<String>| {
        let mut v: Vec<usize> = all.clone().filter(|&i| key(&items[i]).is_some()).collect();
        v.sort_by(|&a, &b| key(&items[b]).cmp(&key(&items[a])));
        v.truncate(20);
        v
    };
    let unwatched: Vec<usize> = all.clone().filter(|&i| !items[i].user_data.as_ref().is_some_and(|u| u.played)).collect();
    let best = |films: &[usize], max: usize| {
        let mut v: Vec<usize> = films.iter().copied().filter(|&i| items[i].community_rating.is_some()).collect();
        v.sort_by(|&a, &b| items[b].community_rating.partial_cmp(&items[a].community_rating).unwrap_or(std::cmp::Ordering::Equal));
        v.truncate(max);
        v
    };

    // dall'ultimo visto: il primo finisce anche nel banner
    let mut resume: Vec<usize> = all.clone().filter(|&i| started(i)).collect();
    resume.sort_by_key(|&i| std::cmp::Reverse(items[i].user_data.as_ref().and_then(|u| u.last_played_date.as_deref())));

    let top = best(&all.clone().collect::<Vec<_>>(), 10);
    let others: Vec<usize> = unwatched.iter().copied().filter(|i| !top.contains(i)).collect();

    let mut rows = vec![
        ("Continua a guardare".to_string(), resume),
        (TOP.to_string(), top),
        ("Consigliati".to_string(), best(&others, 20)),
        ("Aggiunti di recente".to_string(), newest(&|it| it.date_created.clone())),
        (
            "Ultime uscite".to_string(),
            newest(&|it| it.premiere_date.clone().or(it.production_year.map(|y| y.to_string()))),
        ),
        ("Non ancora visti".to_string(), unwatched),
    ];

    rows.retain(|(_, v)| !v.is_empty());
    rows
}

/// Tutti i generi in ordine alfabetico, ognuno con gli indici dei suoi film dentro `items`.
pub fn genres(items: &[Item]) -> Vec<(String, Vec<usize>)> {
    let mut genres = std::collections::BTreeMap::<&str, Vec<usize>>::new();
    for (i, it) in items.iter().enumerate() {
        for g in &it.genres {
            genres.entry(g).or_default().push(i);
        }
    }
    genres.into_iter().map(|(g, films)| (g.to_string(), films)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(json: &str) -> Item {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn righe_della_home() {
        let mut items: Vec<Item> = (0..6)
            .map(|i| {
                let genres = if i < 5 { r#"["Dramma"]"# } else { r#"["Horror"]"# };
                film(&format!(
                    r#"{{"Id":"{i}","Name":"F{i}","ProductionYear":{},"DateCreated":"2026-0{}-01T00:00:00Z","Genres":{genres},
                        "UserData":{{"PlaybackPositionTicks":{}}}}}"#,
                    2000 + i,
                    9 - i,
                    if i == 1 { 600000000 } else { 0 }
                ))
            })
            .collect();
        let rows = home_rows(&items);
        let titles: Vec<&str> = rows.iter().map(|(t, _)| t.as_str()).collect();
        // Nessun voto: niente Consigliati. I generi non sono righe della home.
        assert_eq!(titles, ["Continua a guardare", "Aggiunti di recente", "Ultime uscite", "Non ancora visti"]);
        assert_eq!(rows[0].1, [1]);
        assert_eq!(rows[1].1, [0, 1, 2, 3, 4, 5]);
        // senza PremiereDate vale l'anno: dal più recente
        assert_eq!(rows[2].1, [5, 4, 3, 2, 1, 0]);
        // nessun film iniziato: la riga sparisce
        items[1].user_data = None;
        assert_eq!(home_rows(&items)[0].0, "Aggiunti di recente");
    }

    #[test]
    fn generi_in_ordine_alfabetico() {
        let items = [
            film(r#"{"Id":"a","Name":"A","Genres":["Dramma","Azione"]}"#),
            film(r#"{"Id":"b","Name":"B"}"#),
            film(r#"{"Id":"c","Name":"C","Genres":["Dramma"]}"#),
        ];
        // anche quelli con un film solo
        assert_eq!(genres(&items), [("Azione".to_string(), vec![0]), ("Dramma".to_string(), vec![0, 2])]);
    }

    #[test]
    fn collezione_con_almeno_due_film() {
        let item = |id: &str, name: &str| film(&format!(r#"{{"Id":"{id}","Name":"{name}"}}"#));
        let library = [item("a", "A"), item("b", "B"), item("c", "C")];
        // l'ordine è quello della collezione; un film che non è in libreria non conta
        let c = collection(item("x", "Matrix - Collezione"), &[item("c", "C"), item("z", "Z"), item("a", "A")], &library).unwrap();
        assert_eq!(c.info.name, "Matrix");
        assert_eq!(c.films, [2, 0]);
        assert_eq!(collection(item("g", "Studio Ghibli"), &library, &library).unwrap().info.name, "Studio Ghibli");
        assert!(collection(item("y", "Dune"), &[item("a", "A"), item("z", "Z")], &library).is_none());
    }

    #[test]
    fn continua_a_guardare_dall_ultimo_visto() {
        let started = |date: &str| film(&format!(r#"{{"Id":"x","Name":"x","UserData":{{"PlaybackPositionTicks":1{date}}}}}"#));
        let items = [
            started(r#","LastPlayedDate":"2026-12-18T21:00:00.1234567Z""#),
            // senza data: in fondo
            started(""),
            started(r#","LastPlayedDate":"2026-12-21T20:00:00Z""#),
        ];
        assert_eq!(home_rows(&items)[0], ("Continua a guardare".to_string(), vec![2, 0, 1]));
    }

    #[test]
    fn righe_top_consigliati_e_non_visti() {
        // i film 2 e 9 sono già visti
        let items: Vec<Item> = (0..14)
            .map(|i| {
                film(&format!(
                    r#"{{"Id":"{i}","Name":"F{i}","CommunityRating":{},"UserData":{{"Played":{}}}}}"#,
                    i as f32 / 2.0,
                    i == 2 || i == 9
                ))
            })
            .collect();
        let rows = home_rows(&items);
        // più votati prima: nei Top 10 anche un film visto
        assert_eq!(rows[0], (TOP.to_string(), vec![13, 12, 11, 10, 9, 8, 7, 6, 5, 4]));
        // niente film visti e niente doppioni della Top 10
        assert_eq!(rows[1], ("Consigliati".to_string(), vec![3, 1, 0]));
        assert_eq!(rows[2], ("Non ancora visti".to_string(), vec![0, 1, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13]));
        assert_eq!(rows.len(), 3);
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
            "MediaSources":[{"Id":"s","Name":"4K","Container":"mkv","Size":4823169528,"MediaStreams":[
              {"Index":0,"Type":"Video","Codec":"hevc","Width":3840,"Height":1600,"VideoRangeType":"DOVIWithHDR10"},
              {"Index":1,"Type":"Audio","Codec":"ac3","Language":"ita","ChannelLayout":"5.1"},
              {"Index":2,"Type":"Audio","Codec":"dts","Language":"eng","ChannelLayout":"5.1(side)"},
              {"Index":3,"Type":"Subtitle","Codec":"subrip","Language":"ita"},
              {"Index":4,"Type":"Subtitle","Codec":"PGSSUB","Language":"ita"},
              {"Index":5,"Type":"Subtitle","Codec":"subrip","Language":"eng"}]},
              {"Id":"t","Container":"avi","MediaStreams":[]}]}"#,
        );
        assert_eq!(facts(&item, 1).last(), Some(&("File".to_string(), "AVI".to_string())));
        assert_eq!(version(&item.media_sources[0]), "4K  ·  4K · HEVC · Dolby Vision  ·  4,8 GB");
        assert_eq!(version(&item.media_sources[1]), "");
        assert_eq!(quality(&item.media_sources[0]), ("4K".to_string(), "Dolby Vision · 2 lingue".to_string()));
        assert_eq!(quality(&item.media_sources[1]), Default::default());
        // una lingua sola ha il suo nome, quelle non indicate non contano
        let source = |audio: &str| {
            let json = format!(r#"{{"Id":"q","MediaStreams":[{{"Index":0,"Type":"Video","Width":1920,"Height":800}}{audio}]}}"#);
            quality(&serde_json::from_str(&json).unwrap()).1
        };
        assert_eq!(source(r#",{"Index":1,"Type":"Audio","Language":"ita"},{"Index":2,"Type":"Audio"}"#), "Italiano");
        assert_eq!(source(""), "Video");
        let rows = facts(&item, 0);
        let get = |k: &str| rows.iter().find(|(l, _)| l == k).map(|(_, v)| v.as_str());
        assert_eq!(get("Regia"), Some("Quentin Tarantino"));
        assert_eq!(get("Cast"), Some("Uma Thurman"));
        assert_eq!(get("Sceneggiatura"), None);
        assert_eq!(get("Video"), Some("4K · HEVC · Dolby Vision"));
        assert_eq!(picture(&item), "4K · HEVC · Dolby Vision · 3840 × 1600");
        assert_eq!(get("Audio"), Some("Italiano · Dolby Digital 5.1\nInglese · DTS 5.1"));
        assert_eq!(get("Sottotitoli"), Some("Italiano, Inglese"));
        assert_eq!(get("File"), Some("MKV · 4,8 GB"));
    }

    #[test]
    fn risoluzione_da_larghezza_o_altezza() {
        let name = |w: i32, h: i32| {
            resolution(&serde_json::from_str(&format!(r#"{{"Index":0,"Type":"Video","Width":{w},"Height":{h}}}"#)).unwrap())
        };
        // cinemascope, 16:9, quasi quadrati
        assert_eq!([name(3840, 1600), name(3840, 2160), name(3580, 2160)], ["4K"; 3]);
        assert_eq!([name(1920, 800), name(1920, 1080), name(1440, 1080)], ["1080p"; 3]);
        assert_eq!([name(1280, 536), name(960, 720)], ["720p"; 2]);
        assert_eq!(name(720, 576), "576p");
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

        // apostrofo tipografico nel titolo, o nella ricerca; lettere di altre lingue
        assert!(matches(&fold("L’eterna giovinezza"), "l'eterna"));
        assert!(matches(&fold("C'era una volta"), "c’era"));
        assert!(matches(&fold("Miloš Forman"), "milos forman"));
        assert!(matches(&fold("Krzysztof Kieślowski"), "kieslowski"));

        // regista assente, come sul server di casa: si trova dallo sceneggiatore
        let senza_regia = film(
            r#"{"Id": "2", "Name": "Pulp Fiction", "Genres": ["Thriller", "Crime"],
                "People": [{"Name": "John Travolta", "Type": "Actor"}, {"Name": "Quentin Tarantino", "Type": "Writer"}]}"#,
        );
        assert!(matches(&search_key(&senza_regia), "tarantino crime"));
        assert!(matches(&search_key(&senza_regia), "travolta"));
    }

    #[test]
    fn date_di_nascita() {
        // mezzanotte italiana scritta in UTC: è il giorno dopo
        assert_eq!(day("1963-12-17T23:00:00.0000000Z"), Some((1963, 12, 18)));
        assert_eq!(day("1980-06-30T22:00:00.0000000Z"), Some((1980, 7, 1)));
        assert_eq!(day("1999-12-31T23:00:00.0000000Z"), Some((2000, 1, 1)));
        assert_eq!(day("2000-02-28T23:00:00Z"), Some((2000, 2, 29)));
        assert_eq!(day("1950-03-05T00:00:00.0000000Z"), Some((1950, 3, 5)));
        assert_eq!(day("1950-03-05"), Some((1950, 3, 5)));
        assert_eq!(day("non è una data"), None);
        assert_eq!(day("1950-13-05"), None);
        assert_eq!(long_date((1963, 12, 18)), "18 dicembre 1963");
        assert_eq!(age((1963, 12, 18), (2026, 12, 17)), 62);
        assert_eq!(age((1963, 12, 18), (2026, 12, 18)), 63);
        // oggi è dopo il giorno in cui è stato scritto questo test
        assert!(today() >= (2026, 12, 17));
    }

    #[test]
    fn righe_del_profilo() {
        let vivo = PersonDetails {
            premiere_date: Some("1963-12-17T23:00:00.0000000Z".into()),

            ..Default::default()
        };
        assert_eq!(
            life(&vivo, (2026, 12, 17)),
            ("62 anni".to_string(), "18 dicembre 1963".to_string())
        );
        let morto = PersonDetails {
            premiere_date: Some("1925-03-25T23:00:00Z".into()),
            end_date: Some("1979-10-05T23:00:00Z".into()),
            ..Default::default()
        };
        assert_eq!(
            life(&morto, (2026, 12, 17)),
            ("54 anni".to_string(), "26 marzo 1925 – 6 ottobre 1979".to_string())
        );
        assert_eq!(life(&PersonDetails::default(), (2026, 12, 17)), Default::default());
    }

    #[test]
    fn ruoli_e_wikipedia() {
        assert_eq!(roles(["Actor", "Writer", "Actor", "Producer"]), "Sceneggiatura · Recitazione · Produzione");
        assert_eq!(roles(["Composer"]), "");
        let attore = Person { id: "p1".into(), name: "Brad Pitt".into(), role: Some("Tyler Durden".into()), primary_image_tag: None, kind: "Actor".into() };
        assert_eq!(credit(&attore), "Tyler Durden");
        let autore = Person { kind: "Writer".into(), role: Some("Screenplay".into()), ..attore };
        assert_eq!(credit(&autore), "Sceneggiatura");

        let mut p = PersonDetails { name: "Brad Pitt".into(), ..Default::default() };
        assert_eq!(wikipedia(&p), "https://it.wikipedia.org/w/index.php?search=Brad+Pitt");
        p.provider_ids.insert("Imdb".into(), "nm0000093".into());
        assert_eq!(wikipedia(&p), "https://hub.toolforge.org/P345:nm0000093?site=wikipedia&lang=it%2Cen");
    }
}
