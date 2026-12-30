// Nasconde la finestra del terminale nelle build di rilascio.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod details;
mod jellyfin;
mod player;
mod posters;
mod video;

use jellyfin::TICKS_PER_SEC;
use player::End;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event, winit::platform::windows::WindowAttributesExtWindows};
use slint::{Model, ModelRc, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

slint::include_modules!();

fn to_movie(it: &jellyfin::Item) -> Movie {
    let position = it.user_data.as_ref().map_or(0, |u| u.playback_position_ticks);
    Movie {
        id: it.id.as_str().into(),
        title: it.name.as_str().into(),
        year: it.production_year.map(|y| y.to_string()).unwrap_or_default().into(),
        poster: Default::default(),
        position: (position as f64 / TICKS_PER_SEC) as f32,
        duration: (it.run_time_ticks.unwrap_or(0) as f64 / TICKS_PER_SEC) as f32,
        played: it.user_data.as_ref().is_some_and(|u| u.played),
        search: details::search_key(it).into(),
        collection: false,
    }
}

type Shown = slint::FilterModel<ModelRc<Movie>, Box<dyn Fn(&Movie) -> bool>>;

/// Vista filtrata di tutti i film: segue la ricerca e anche le locandine che arrivano dopo.
fn shown_model(ui: &AppWindow, all: ModelRc<Movie>) -> ModelRc<Movie> {
    let weak = ui.as_weak();
    let filter: Box<dyn Fn(&Movie) -> bool> =
        Box::new(move |m| weak.upgrade().is_none_or(|ui| details::matches(&m.search, &ui.get_search())));
    ModelRc::new(Shown::new(all, filter))
}

fn find_movie(ui: &AppWindow, id: &str) -> Option<Movie> {
    ui.get_movies().iter().find(|m| m.id == id)
}

/// Cambia le card di quel film, ovunque siano mostrate (le righe della home usano `movies`).
fn update_cards(ui: &AppWindow, id: &str, change: impl Fn(&mut Movie)) {
    for model in [ui.get_movies(), ui.get_collections(), ui.get_similar(), ui.get_profile_movies()] {
        for i in 0..model.row_count() {
            if let Some(mut m) = model.row_data(i).filter(|m| m.id == id) {
                change(&mut m);
                model.set_row_data(i, m);
            }
        }
    }
}

/// Scarica le locandine man mano che le card compaiono vicino allo schermo (`Posters.want`).
fn start_posters(ui: &AppWindow) {
    let (tx, rx) = mpsc::channel::<(String, String)>();
    ui.global::<Posters>().on_want(move |id| {
        // Togliere il tag dalla mappa evita di chiedere due volte lo stesso film.
        if let Some(tag) = POSTER_TAGS.with_borrow_mut(|t| t.remove(id.as_str())) {
            let _ = tx.send((id.into(), tag));
        }
    });
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..4 {
        let (rx, weak) = (rx.clone(), ui.as_weak());
        std::thread::spawn(move || {
            let dir = posters::dir();
            loop {
                let Ok((id, tag)) = rx.lock().unwrap().recv() else { return };
                let download = || {
                    let s = jellyfin::load_session()?;
                    jellyfin::image(&s, &jellyfin::device_id(), &id, "Primary", posters::WIDTH).ok()
                };
                let buf = posters::load(&dir, &id, &tag, download, decode);
                let sent = weak.upgrade_in_event_loop(move |ui| match buf {
                    Some(buf) => {
                        let poster = slint::Image::from_rgb8(buf);
                        update_cards(&ui, &id, |m| m.poster = poster.clone());
                    }
                    // Non arrivata: si riprova la prossima volta che la card compare.
                    None => POSTER_TAGS.with_borrow_mut(|t| {
                        t.insert(id, tag);
                    }),
                });
                if sent.is_err() {
                    return; // finestra chiusa
                }
            }
        });
    }
}

/// JPEG -> pixel pronti per Slint; l'Image vera si crea nel thread dell'interfaccia.
fn decode(bytes: &[u8]) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    let img = image::load_from_memory(bytes).ok()?.to_rgb8();
    Some(SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height()))
}

/// Logo di un film, se sul banner si legge (`posters::logo`).
fn decode_logo(bytes: &[u8]) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let img = posters::logo(image::load_from_memory(bytes).ok()?.to_rgba8())?;
    Some(SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height()))
}

/// Prepara le anteprime della barra: un thread scarica le griglie che servono e ne ritaglia una alla volta.
/// Finisce quando `PREVIEWS` passa a un altro film o si svuota.
fn start_previews(ui: &AppWindow, s: jellyfin::Session, id: String, version: String, t: jellyfin::Trickplay) {
    let (tx, rx) = mpsc::channel::<f32>();
    PREVIEWS.set(Some(tx));
    ui.global::<Playback>().set_preview_ratio(t.width as f32 / t.height.max(1) as f32);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let show = |img: Option<SharedPixelBuffer<Rgb8Pixel>>| {
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.global::<Playback>().set_preview(img.map(slint::Image::from_rgb8).unwrap_or_default());
            });
        };
        let mut grids: Vec<(u32, image::RgbImage)> = Vec::new();
        let mut last = None;
        while let Ok(seconds) = rx.recv() {
            // il mouse corre: conta solo l'ultimo punto
            let place = t.locate(rx.try_iter().last().unwrap_or(seconds));
            if place == last {
                continue;
            }
            last = place;
            let Some((grid, x, y)) = place else { continue };
            if !grids.iter().any(|(n, _)| *n == grid) {
                // meglio un riquadro vuoto che l'anteprima di un altro punto
                show(None);
                let jpeg = jellyfin::previews(&s, &jellyfin::device_id(), &id, &version, t.width, grid).ok();
                let Some(img) = jpeg.and_then(|b| image::load_from_memory(&b).ok()) else { continue };
                // una griglia aperta occupa circa 17 MB
                if grids.len() == 3 {
                    grids.remove(0);
                }
                grids.push((grid, img.to_rgb8()));
            }
            let Some((_, img)) = grids.iter().find(|(n, _)| *n == grid) else { continue };
            let cut = image::imageops::crop_imm(img, x, y, t.width, t.height).to_image();
            show(Some(SharedPixelBuffer::clone_from_slice(cut.as_raw(), cut.width(), cut.height())));
        }
    });
}

fn resume_label(position: f32) -> SharedString {
    if position > 0.0 { format!("Riprendi da {}", details::clock(position as f64)).into() } else { SharedString::new() }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// Unisce con un punto le parti note.
fn dotted(parts: &[String]) -> String {
    parts.iter().filter(|s| !s.is_empty()).map(String::as_str).collect::<Vec<_>>().join("  ·  ")
}

/// "1999  ·  2 h 19 min", per il banner; vuoto se non si sa niente.
fn year_and_duration(it: &jellyfin::Item) -> String {
    let year = it.production_year.map(|y| y.to_string()).unwrap_or_default();
    dotted(&[year, details::duration(it.run_time_ticks)])
}

/// "1999  ·  2 h 19 min  ·  VM14"
fn meta(it: &jellyfin::Item) -> String {
    dotted(&[year_and_duration(it), details::certification(it.official_rating.as_deref())])
}

/// Completa la scheda con i dati del singolo film.
fn fill_detail(d: &mut Detail, it: &jellyfin::Item) {
    let m = to_movie(it);
    let (trailer_url, trailer_search) = details::trailer(it);
    d.title = m.title;
    d.meta = dotted(&[meta(it), it.genres.join(", ")]).into();
    d.rating = it.community_rating.map(|r| format!("{r:.1}").replace('.', ",")).unwrap_or_default().into();
    d.critic = it.critic_rating.map(|c| format!("{c:.0}%")).unwrap_or_default().into();

    d.tagline = it.taglines.first().cloned().unwrap_or_default().into();
    d.overview = it.overview.clone().unwrap_or_default().into();
    d.position = m.position;
    d.resume = resume_label(m.position);
    d.trailer_url = trailer_url.into();
    d.trailer_search = trailer_search;
    // Sempre almeno una: anche senza file la scheda tecnica ha regia e cast.
    let versions = (0..it.media_sources.len().max(1)).map(|i| {
        let facts = details::facts(it, i).into_iter().map(|(label, value)| Fact { label: label.into(), value: value.into() });
        let src = it.media_sources.get(i);
        let label = src.map(details::version).filter(|l| !l.is_empty()).unwrap_or_else(|| format!("Versione {}", i + 1));
        let (quality, quality_note) = src.map(details::quality).unwrap_or_default();
        Version {
            id: src.map(|s| s.id.as_str().into()).unwrap_or_default(),
            label: label.into(),
            facts: model(facts.collect()),
            quality: quality.into(),
            quality_note: quality_note.into(),
        }
    });
    d.versions = model(versions.collect());
    d.people = model(cast(it).into_iter().map(to_card).collect());
    d.loading = false;
}

/// Righe della home per Slint: indici dentro `movies`, così le locandine che arrivano dopo si vedono anche lì.
fn home_rows(rows: Vec<(String, Vec<usize>)>) -> Vec<Row> {
    rows.into_iter()
        .map(|(title, all)| {
            let all: Vec<i32> = all.into_iter().map(|i| i as i32).collect();
            // la riga ne mostra al massimo 20: oltre si apre il filtro
            Row {
                ranked: title == details::TOP,
                title: title.into(),
                idx: model(all.iter().take(20).copied().collect()),
                all: model(all),
                collections: false,
            }
        })
        .collect()
}

/// Quanto la home aspetta le collezioni prima di comparire senza.
const COLLECTIONS_WAIT: Duration = Duration::from_secs(3);

/// Collezioni del server con almeno due film. Con un errore restano quelle arrivate, e l'errore si restituisce a parte.
fn load_collections(
    s: &jellyfin::Session,
    dev: &str,
    library: &[jellyfin::Item],
    wait: Duration,
) -> (Vec<details::Collection>, Option<String>) {
    let (tx, rx) = mpsc::channel();
    let (s, dev) = (s.clone(), dev.to_string());
    std::thread::spawn(move || match jellyfin::collections(&s, &dev) {
        // shortcut: una richiesta per collezione, in fila (circa 10 ms l'una in casa): da fare insieme se diventano decine
        Ok(all) => {
            for info in all {
                let films = jellyfin::collection_movies(&s, &dev, &info.id);
                if tx.send(films.map(|f| (info, f))).is_err() {
                    return; // attesa finita
                }
            }
        }
        Err(e) => {
            let _ = tx.send(Err(e));
        }
    });
    let end = Instant::now() + wait;
    let (mut found, mut error) = (Vec::new(), None);
    loop {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(Ok((info, films))) => found.extend(details::collection(info, &films, library)),
            Ok(Err(e)) => error = Some(e),
            Err(mpsc::RecvTimeoutError::Disconnected) => return (found, error),
            Err(mpsc::RecvTimeoutError::Timeout) => return (found, Some(jellyfin::NO_ANSWER.into())),
        }
    }
}

/// Una riga per ogni collezione di cui il film fa parte, con gli altri film.
fn film_collections(id: &str, movies: &ModelRc<Movie>) -> ModelRc<Row> {
    let Some(film) = movies.iter().position(|m| m.id == id) else { return ModelRc::default() };
    COLLECTIONS.with_borrow(|all| {
        let rows = all.iter().filter(|c| c.films.contains(&film)).map(|c| {
            let others = model(c.films.iter().filter(|&&i| i != film).map(|&i| i as i32).collect());
            Row { title: format!("Fa parte di: {}", c.info.name).into(), idx: others.clone(), all: others, ..Default::default() }
        });
        model(rows.collect())
    })
}

/// Scarica l'elenco dei film e lo sfondo del banner; le locandine le chiedono le card (`start_posters`).
fn load_movies(ui: &AppWindow) {
    let Some(s) = jellyfin::load_session() else { return };
    ui.set_status("Caricamento...".into());
    ui.set_loading(true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let dev = jellyfin::device_id();
        let items = jellyfin::movies(&s, &dev);
        let (collections, missing) = items.as_deref().map(|v| load_collections(&s, &dev, v, COLLECTIONS_WAIT)).unwrap_or_default();
        let rows = items.as_deref().map(details::home_rows).unwrap_or_default();
        let genres = items.as_deref().map(details::genres).unwrap_or_default();
        // Film in evidenza: il primo della prima riga (iniziato, altrimenti consigliato). I Top 10 possono essere già visti.
        let hero_i = rows.iter().find(|(t, _)| t != details::TOP).and_then(|(_, v)| v.first().copied());
        let hero = items.as_ref().ok().zip(hero_i).map(|(v, i)| v[i].id.clone());
        let failed = items.is_err();
        // Usciti nel frattempo, o entrati con un altro utente: questi non sono i suoi film.
        let asked = s.clone();
        let current = move || jellyfin::load_session().as_ref() == Some(&asked);
        let still = current.clone();
        let _ = weak.upgrade_in_event_loop(move |ui| match items {
            _ if !still() => {}
            Ok(items) => {
                ui.set_loading(false);
                // al centro della pagina, se la libreria è vuota
                ui.set_status(if items.is_empty() { "Nessun film sul server" } else { "" }.into());
                if let Some(e) = missing {
                    ui.set_notice(format!("Non tutte le collezioni sono state caricate: {e}").into());
                }
                // Dopo un film l'elenco si ricarica: restano le locandine già scaricate e gli attori con cui si cerca.
                let card = |it: &jellyfin::Item| {
                    let new = to_movie(it);
                    match ui.get_movies().iter().chain(ui.get_collections().iter()).find(|m| m.id == new.id) {
                        Some(old) => Movie { poster: old.poster, search: old.search, ..new },
                        None => new,
                    }
                };
                let movies: Vec<Movie> = items.iter().map(card).collect();
                let covers: Vec<Movie> = collections.iter().map(|c| Movie { collection: true, ..card(&c.info) }).collect();
                // Film senza locandina sul server: nessun tag, resta il riquadro con il titolo.
                POSTER_TAGS.set(
                    items
                        .iter()
                        .chain(collections.iter().map(|c| &c.info))
                        .zip(movies.iter().chain(&covers))
                        .filter(|(_, m)| m.poster.size().width == 0)
                        .filter_map(|(it, _)| Some((it.id.clone(), it.image_tags.get("Primary")?.clone())))
                        .collect(),
                );
                let mut rows = home_rows(rows);
                if !covers.is_empty() {
                    let at = rows.iter().position(|r| r.title == "Ultime uscite").map_or(rows.len(), |i| i + 1);
                    let all = model((0..covers.len() as i32).collect());
                    rows.insert(at, Row { title: "Collezioni".into(), idx: all.clone(), all, collections: true, ranked: false });
                }
                COLLECTIONS.set(collections);
                ui.set_collections(model(covers));
                // Le righe possono cambiare (es. nasce "Continua a guardare"): il filtro scelto si ritrova per titolo.
                // I generi sono numerati dopo le righe.
                let genres = home_rows(genres);
                let sel = ui.get_rows().iter().chain(ui.get_genres().iter()).nth(ui.get_home_sel() as usize).map(|r| r.title);
                let same = rows.iter().chain(&genres).position(|r| Some(&r.title) == sel.as_ref());
                ui.set_home_sel(same.map_or(-1, |i| i as i32));
                // nella barra in alto, scorrendo, restano solo questi filtri
                let main_rows = ["Continua a guardare", "Collezioni", "Aggiunti di recente", "Ultime uscite"];
                ui.set_main_rows(model(
                    main_rows.iter().filter_map(|t| rows.iter().position(|r| r.title == *t)).map(|i| i as i32).collect(),
                ));
                // la Top 10 è solo una riga, senza pulsante tra i filtri
                ui.set_filter_rows(model((0..rows.len()).filter(|&i| !rows[i].ranked).map(|i| i as i32).collect()));
                ui.set_rows(model(rows));
                ui.set_genres(model(genres));
                if let Some(i) = hero_i {
                    // film diverso: via lo sfondo del precedente
                    if ui.get_movies().row_data(ui.get_hero_index() as usize).is_some_and(|m| m.id != movies[i].id) {
                        ui.set_hero_image(Default::default());
                        ui.set_hero_logo(Default::default());
                    }
                    ui.set_hero_index(i as i32);
                    ui.set_hero_meta(year_and_duration(&items[i]).into());
                    ui.set_hero_text(items[i].overview.clone().unwrap_or_default().into());
                }
                let all = model(movies);
                ui.set_shown(shown_model(&ui, all.clone()));
                // gli indici possono essere cambiati: vale anche per la scheda aperta
                ui.set_detail_collections(film_collections(&ui.get_detail().id, &all));
                ui.set_movies(all);
            }
            Err(e) => {
                ui.set_loading(false);
                match ui.get_movies().row_count() {
                    0 => ui.set_status(e.into()),
                    // I film di prima restano: l'errore va nell'avviso, che si vede anche con la pagina scorsa.
                    _ => {
                        ui.set_status("".into());
                        ui.set_notice(e.into());
                    }
                }
            }
        });
        if let Some(id) = hero {
            let current = current.clone();
            let logo = jellyfin::image(&s, &dev, &id, "Logo", 700).ok().and_then(|b| decode_logo(&b));
            let backdrop = jellyfin::image(&s, &dev, &id, "Backdrop", 1280).ok().and_then(|b| decode(&b));
            // insieme, così il banner cambia una volta sola
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if !current() {
                    return;
                }
                if let Some(buf) = logo {
                    ui.set_hero_logo(slint::Image::from_rgba8(buf));
                }
                if let Some(buf) = backdrop {
                    ui.set_hero_image(slint::Image::from_rgb8(buf));
                }
            });
        }
        if failed {
            return;
        }
        // Per ultime, a home già visibile: fino a qui la ricerca non trova le persone.
        let people = jellyfin::movies_with_people(&s, &dev);
        let _ = weak.upgrade_in_event_loop(move |ui| match people {
            _ if !current() => {}
            Ok(items) => {
                PEOPLE.set(index_people(&items));
                for it in &items {
                    let search = details::search_key(it);
                    update_cards(&ui, &it.id, |m| m.search = search.as_str().into());
                }
                search_people(&ui);
            }
            Err(e) => ui.set_notice(format!("La ricerca non trova attori e autori: {e}").into()),
        });
    });
}

/// Menu delle locandine: segna il film come visto o no e lo toglie da "Continua a guardare".
fn mark(ui: &AppWindow, id: &str, played: bool) {
    let Some(s) = jellyfin::load_session() else { return };
    ui.set_notice("".into());
    let id = id.to_string();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let done = jellyfin::set_watched(&s, &jellyfin::device_id(), &id, played);
        let _ = weak.upgrade_in_event_loop(move |ui| match done {
            Ok(()) => {
                update_cards(&ui, &id, |m| {
                    m.position = 0.0;
                    m.played = played;
                });
                // rifà le righe della home e il banner
                load_movies(&ui);
            }
            Err(e) => ui.set_notice(format!("Film non aggiornato: {e}").into()),
        });
    });
}

/// Colore di una pagina dalla sua locandina: tonalità e saturazione, zero se non ce n'è uno.
fn tint_of(poster: &slint::Image) -> (f32, f32) {
    poster.to_rgb8().and_then(|b| posters::tint(b.as_bytes())).unwrap_or_default()
}

/// Apre la scheda subito con i dati della griglia, poi la completa dal server.
fn open_detail(ui: &AppWindow, id: &str) {
    let Some(s) = jellyfin::load_session() else { return };
    let base = find_movie(ui, id).unwrap_or_default();
    // Riaprendo lo stesso film resta la versione scelta.
    if ui.get_detail().id != id {
        ui.set_detail_version(0);
    }
    let mut detail = Detail {
        id: id.into(),
        title: base.title,
        meta: base.year,
        poster: base.poster,
        position: base.position,
        resume: resume_label(base.position),
        loading: true,
        ..Default::default()
    };
    (detail.hue, detail.saturation) = tint_of(&detail.poster);
    ui.set_detail(detail);
    ui.set_similar(ModelRc::default());
    ui.set_detail_collections(film_collections(id, &ui.get_movies()));
    ui.set_notice("".into());
    ui.set_detail_open(true);

    let id = id.to_string();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let dev = jellyfin::device_id();
        let item = jellyfin::item(&s, &dev, &id);
        let similar = jellyfin::similar(&s, &dev, &id).unwrap_or_default();
        let poster = jellyfin::image(&s, &dev, &id, "Primary", 460).ok().and_then(|b| decode(&b));

        let asked = id.clone();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            // Nel frattempo si è aperto un altro film.
            let mut d = ui.get_detail();
            if d.id != asked.as_str() {
                return;
            }
            match &item {
                Ok(it) => fill_detail(&mut d, it),
                Err(e) => {
                    d.loading = false;
                    ui.set_notice(e.into());
                }
            }
            if let Some(p) = poster {
                // il colore preso dalla locandina piccola resta: cambiarlo a pagina aperta si noterebbe
                let known = d.poster.size().width > 0;
                d.poster = slint::Image::from_rgb8(p);
                if !known {
                    (d.hue, d.saturation) = tint_of(&d.poster);
                }
            }
            ui.set_detail(d);
            if let Ok(it) = &item {
                load_photos(&ui, &cast(it));
            }
            // Le locandine già scaricate si prendono dalla griglia, le altre le chiedono le card.
            let similar: Vec<Movie> = similar
                .iter()
                .map(|it| Movie { poster: find_movie(&ui, &it.id).map(|m| m.poster).unwrap_or_default(), ..to_movie(it) })
                .collect();
            ui.set_similar(model(similar));
        });
        // per ultimo: è solo un ornamento e non deve ritardare i dati
        if let Some(buf) = jellyfin::image(&s, &dev, &id, "Backdrop", 1280).ok().and_then(|b| decode(&b)) {
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let mut d = ui.get_detail();
                if d.id == id.as_str() {
                    d.backdrop = slint::Image::from_rgb8(buf);
                    ui.set_detail(d);
                }
            });
        }
    });
}

/// Persona che compare nei film della libreria, per la ricerca.
struct Known {
    person: jellyfin::Person,
    /// nome in minuscolo e senza accenti
    key: String,
    films: usize,
    kinds: Vec<String>,
}

thread_local! {
    /// Locandine non ancora chieste: id del film -> tag dell'immagine.
    static POSTER_TAGS: RefCell<HashMap<String, String>> = RefCell::default();
    /// Foto delle persone già scaricate (thread dell'interfaccia): la ricerca le richiede a ogni tasto.
    static PHOTOS: RefCell<HashMap<String, slint::Image>> = RefCell::default();
    /// Secondi di cui la barra del player vuole l'anteprima, se il film in corso le ha.
    static PREVIEWS: RefCell<Option<mpsc::Sender<f32>>> = RefCell::default();
    /// Collezioni mostrate: gli indici seguono `movies`, si aggiornano insieme.
    static COLLECTIONS: RefCell<Vec<details::Collection>> = RefCell::default();
    /// Registi, sceneggiatori e attori dei film della libreria.
    static PEOPLE: RefCell<Vec<Known>> = RefCell::default();
}

fn index_people(items: &[jellyfin::Item]) -> Vec<Known> {
    let mut by_id: HashMap<&str, Known> = HashMap::new();
    for it in items {
        let mut counted = HashSet::new();
        for p in it.people.iter().filter(|p| !p.id.is_empty()) {
            if !matches!(p.kind.as_str(), "Director" | "Writer" | "Actor" | "GuestStar") {
                continue;
            }
            let k = by_id.entry(&p.id).or_insert_with(|| Known {
                person: p.clone(),
                key: details::fold(&p.name),
                films: 0,
                kinds: Vec::new(),
            });
            if counted.insert(p.id.as_str()) {
                k.films += 1;
            }
            if !k.kinds.contains(&p.kind) {
                k.kinds.push(p.kind.clone());
            }
        }
    }
    by_id.into_values().collect()
}

/// Persone il cui nome contiene tutte le parole cercate, prima chi ha più film sul server.
fn search_people(ui: &AppWindow) {
    let query = ui.get_search();
    // Con una o due lettere comparirebbero centinaia di nomi.
    if query.trim().chars().count() < 3 {
        ui.set_people(ModelRc::default());
        return;
    }
    let found: Vec<jellyfin::Person> = PEOPLE.with_borrow(|all| {
        let mut hits: Vec<&Known> = all.iter().filter(|k| details::matches(&k.key, &query)).collect();
        hits.sort_by(|a, b| b.films.cmp(&a.films).then_with(|| a.key.cmp(&b.key)));
        hits.truncate(12);
        let cards = hits.iter().map(|k| PersonCard {
            credit: format!("{} · {} film", details::roles(k.kinds.iter().map(String::as_str)), k.films).into(),
            ..to_card(&k.person)
        });
        ui.set_people(model(cards.collect()));
        hits.iter().map(|k| k.person.clone()).collect()
    });
    load_photos(ui, &found.iter().collect::<Vec<_>>());
}

fn to_card(p: &jellyfin::Person) -> PersonCard {
    PersonCard {
        id: p.id.as_str().into(),
        name: p.name.as_str().into(),
        credit: details::credit(p).into(),
        photo: Default::default(),
    }
}

/// Regia e sceneggiatura, poi il cast principale; ognuno una volta sola.
fn cast(it: &jellyfin::Item) -> Vec<&jellyfin::Person> {
    let authors = it.people.iter().filter(|p| p.kind == "Director" || p.kind == "Writer");
    let actors = it.people.iter().filter(|p| p.kind == "Actor" || p.kind == "GuestStar").take(12);
    let mut seen = HashSet::new();
    authors.chain(actors).filter(|p| !p.id.is_empty() && seen.insert(p.id.as_str())).collect()
}

/// Mette la foto nelle card di quella persona, ovunque siano mostrate.
fn apply_photo(ui: &AppWindow, id: &str, photo: &slint::Image) {
    for model in [ui.get_detail().people, ui.get_people()] {
        for i in 0..model.row_count() {
            if let Some(mut c) = model.row_data(i).filter(|c| c.id == id) {
                c.photo = photo.clone();
                model.set_row_data(i, c);
            }
        }
    }
}

/// Foto delle persone: dalla memoria se già scaricate, altrimenti dal server in un thread.
fn load_photos(ui: &AppWindow, people: &[&jellyfin::Person]) {
    let Some(s) = jellyfin::load_session() else { return };
    let mut missing = Vec::new();
    for p in people.iter().filter(|p| p.primary_image_tag.is_some()) {
        match PHOTOS.with_borrow(|c| c.get(&p.id).cloned()) {
            Some(img) => apply_photo(ui, &p.id, &img),
            None => missing.push(p.id.clone()),
        }
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let dev = jellyfin::device_id();
        for id in missing {
            let Some(buf) = jellyfin::image(&s, &dev, &id, "Primary", 260).ok().and_then(|b| decode(&b)) else { continue };
            let sent = weak.upgrade_in_event_loop(move |ui| {
                let img = slint::Image::from_rgb8(buf);
                apply_photo(&ui, &id, &img);
                PHOTOS.with_borrow_mut(|c| c.insert(id, img));
            });
            if sent.is_err() {
                break; // finestra chiusa
            }
        }
    });
}

/// Apre il profilo di una persona: subito nome e foto della card, poi il resto dal server.
fn open_person(ui: &AppWindow, id: &str) {
    let Some(s) = jellyfin::load_session() else { return };
    let card = ui.get_detail().people.iter().chain(ui.get_people().iter()).find(|c| c.id == id).unwrap_or_default();
    // Resta il colore del film da cui si arriva; dalla ricerca lo dà il primo film che ne ha uno.
    let film = ui.get_detail_open().then(|| ui.get_detail());
    let (hue, saturation) = film.as_ref().map(|d| (d.hue, d.saturation)).unwrap_or_default();
    ui.set_profile(Profile { id: id.into(), name: card.name, photo: card.photo, hue, saturation, loading: true, ..Default::default() });
    ui.set_profile_movies(ModelRc::default());
    ui.set_notice("".into());
    let from_search = film.is_none();
    ui.set_person_return(film.map(|d| d.id).unwrap_or_default());
    ui.set_detail_open(false);
    ui.set_person_open(true);

    let id = id.to_string();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let dev = jellyfin::device_id();
        let person = jellyfin::person(&s, &dev, &id);
        let movies = jellyfin::person_movies(&s, &dev, &id).unwrap_or_default();
        let photo = jellyfin::image(&s, &dev, &id, "Primary", 460).ok().and_then(|b| decode(&b));
        let color = |m: &jellyfin::Item| {
            let poster = jellyfin::image(&s, &dev, &m.id, "Primary", posters::WIDTH).ok().and_then(|b| decode(&b))?;
            posters::tint(poster.as_bytes())
        };
        let tint = if from_search { movies.iter().take(3).find_map(color) } else { None };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            // Nel frattempo si è aperta un'altra persona.
            let mut p = ui.get_profile();
            if p.id != id.as_str() {
                return;
            }
            p.loading = false;
            match person {
                Ok(d) => {
                    let kinds = movies.iter().flat_map(|m| &m.people).filter(|x| x.id == id).map(|x| x.kind.as_str());
                    let about = [details::roles(kinds), d.production_locations.first().cloned().unwrap_or_default()];
                    p.about = about.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ·  ").into();
                    p.name = d.name.as_str().into();
                    p.overview = d.overview.clone().unwrap_or_default().into();
                    p.wikipedia = details::wikipedia(&d).into();
                    let (life, note) = details::life(&d, details::today());
                    (p.life, p.life_note) = (life.into(), note.into());
                }
                Err(e) => ui.set_notice(e.into()),
            }
            if let Some(buf) = photo {
                p.photo = slint::Image::from_rgb8(buf);
            }
            if let Some(t) = tint {
                (p.hue, p.saturation) = t;
            }
            ui.set_profile(p);
            // Le locandine già scaricate si prendono dalla griglia, le altre le chiedono le card.
            let movies: Vec<Movie> = movies
                .iter()
                .map(|it| Movie { poster: find_movie(&ui, &it.id).map(|m| m.poster).unwrap_or_default(), ..to_movie(it) })
                .collect();
            ui.set_profile_movies(model(movies));
        });
    });
}

/// Apre la pagina di una collezione, che è quella del profilo con locandina, trama e film.
fn open_collection(ui: &AppWindow, id: &str) {
    let Some(s) = jellyfin::load_session() else { return };
    let library = ui.get_movies();
    let Some((overview, movies)) = COLLECTIONS.with_borrow(|all| {
        let c = all.iter().find(|c| c.info.id == id)?;
        let movies = c.films.iter().filter_map(|&i| library.row_data(i)).collect();
        Some((c.info.overview.clone().unwrap_or_default(), movies))
    }) else {
        return;
    };
    let card = ui.get_collections().iter().find(|m| m.id == id).unwrap_or_default();
    let (hue, saturation) = tint_of(&card.poster);
    ui.set_profile(Profile {
        id: id.into(),
        hue,
        saturation,
        name: card.title,
        photo: card.poster,
        overview: overview.into(),
        collection: true,
        ..Default::default()
    });
    ui.set_profile_movies(model(movies));
    ui.set_notice("".into());
    ui.set_person_return("".into());
    ui.set_person_open(true);

    // La locandina della home è piccola: qui serve più nitida.
    let id = id.to_string();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let photo = jellyfin::image(&s, &jellyfin::device_id(), &id, "Primary", 460).ok().and_then(|b| decode(&b));
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let mut p = ui.get_profile();
            if let Some(buf) = photo.filter(|_| p.id == id.as_str()) {
                p.photo = slint::Image::from_rgb8(buf);
                ui.set_profile(p);
            }
        });
    });
}

/// Apre trailer e Wikipedia nel browser. L'indirizzo arriva dai metadati del server: si accetta solo https.
fn open_url(url: &str) -> Result<(), String> {
    let u = reqwest::Url::parse(url).map_err(|_| "Indirizzo non valido".to_string())?;
    if u.scheme() != "https" {
        return Err("Indirizzo non valido".into());
    }
    // Non `explorer <indirizzo>`: se contiene "=", come quelli di YouTube, apre la cartella Documenti.
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            window: *const u16,
            verb: *const u16,
            file: *const u16,
            args: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }
    const SHOW_NORMAL: i32 = 1;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("open"), wide(u.as_str()));
    let none = std::ptr::null();
    // SAFETY: i due testi finiscono con zero e vivono fino al ritorno; gli altri parametri possono essere nulli.
    let done = unsafe { ShellExecuteW(none, verb.as_ptr(), file.as_ptr(), none, none, SHOW_NORMAL) };
    // per Windows fino a 32 è un errore
    if done > 32 { Ok(()) } else { Err(format!("Impossibile aprire il browser (errore {done})")) }
}

/// Finché è attivo Windows non spegne lo schermo e non sospende il PC. Vale per il thread che chiama:
/// va usato sempre da quello dell'interfaccia. Alla chiusura dell'app decade da solo.
fn keep_awake(on: bool) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
    }
    const CONTINUOUS: u32 = 0x8000_0000;
    const SYSTEM_AND_DISPLAY: u32 = 0x1 | 0x2;
    // SAFETY: riceve solo un numero; se la richiesta non riesce resta il comportamento normale di Windows.
    unsafe { SetThreadExecutionState(if on { CONTINUOUS | SYSTEM_AND_DISPLAY } else { CONTINUOUS }) };
}

/// Il pulsante sinistro del mouse è ancora premuto? Se non lo è, Windows non comincia lo spostamento e
/// winit, che lo crede in corso, ignora tutti quelli dopo.
fn left_button_down() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetKeyState(key: i32) -> i16;
    }
    // SAFETY: riceve solo un numero; 1 è il pulsante sinistro.
    unsafe { GetKeyState(1) < 0 }
}

fn leave_player(ui: &AppWindow) {
    PREVIEWS.set(None);
    ui.set_playing(false);
    ui.window().set_fullscreen(false);
}

/// Porta nella barra del player un cambiamento arrivato da mpv.
fn show_change(ui: &AppWindow, change: player::Change) {
    use player::Change;
    let bar = ui.global::<Playback>();
    match change {
        Change::Position(t) => bar.set_position(t as f32),
        Change::Duration(t) => bar.set_duration(t as f32),
        Change::Paused(on) => bar.set_paused(on),
        Change::Volume(v) => bar.set_volume(v as f32),
        Change::Muted(on) => bar.set_muted(on),
        Change::Loading(on) => bar.set_loading(on),
        Change::Failed(why) => bar.set_error(why.into()),
        Change::Speed(v) => bar.set_speed(v as f32),
        Change::Hardware(on) => bar.set_decoder(if on { "Scheda video" } else { "Processore" }.into()),
        Change::Dropped(n) => bar.set_dropped(n),
        Change::Tracks { audio, subtitles } => {
            let options = |t: player::Tracks| {
                model(t.list.into_iter().map(|(value, label)| MenuOption { value: value.into(), label: label.into() }).collect())
            };
            bar.set_audio_current(audio.current);
            bar.set_audio(options(audio));
            bar.set_subtitles_current(subtitles.current);
            bar.set_subtitles_pictures(subtitles.pictures);
            bar.set_subtitles(options(subtitles));
        }
        Change::Chapters(list) => {
            bar.set_chapters(model(list.into_iter().map(|c| Chapter { title: c.title.into(), time: c.time as f32 }).collect()))
        }
    }
}

/// Stile dei sottotitoli scelto nel menu del player.
fn subtitle_style(ui: &AppWindow) -> player::SubtitleStyle {
    let bar = ui.global::<Playback>();
    player::SubtitleStyle {
        size: bar.get_subtitle_size(),
        yellow: bar.get_subtitle_color() == 1,
        boxed: bar.get_subtitle_box() == 1,
    }
}

/// Finestra com'era alla chiusura, ricordata su questo PC (`finestra.json`), in pixel logici.
#[derive(serde::Serialize, serde::Deserialize)]
struct WindowSize {
    width: f32,
    height: f32,
    maximized: bool,
}

impl WindowSize {
    fn file() -> std::path::PathBuf {
        posters::data_dir().join("finestra.json")
    }

    fn load() -> Option<Self> {
        serde_json::from_slice(&std::fs::read(Self::file()).ok()?).ok()
    }

    /// A schermo intero o ridotta a icona non è una dimensione scelta: resta quella di prima.
    fn save(window: &slint::Window) {
        if window.is_fullscreen() || window.is_minimized() {
            return;
        }
        let size = window.size().to_logical(window.scale_factor());
        let mut now = WindowSize { width: size.width, height: size.height, maximized: window.is_maximized() };
        // Ingrandita: si ricorda anche la dimensione a cui tornare.
        if now.maximized {
            (now.width, now.height) = Self::load().map_or((1280.0, 800.0), |old| (old.width, old.height));
        }
        let _ = posters::save(&Self::file(), &serde_json::to_vec(&now).unwrap_or_default());
    }
}

fn main() -> Result<(), slint::PlatformError> {
    // OpenGL normale, non ES: nello stesso contesto disegna anche mpv (`video.rs`).
    slint::BackendSelector::new()
        .require_opengl_with_version(3, 3)
        // senza la barra di Windows la finestra perderebbe anche l'ombra
        .with_winit_window_attributes_hook(|a| a.with_undecorated_shadow(true))
        .select()?;
    let ui = AppWindow::new()?;
    start_posters(&ui);
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());

    if let Some(w) = WindowSize::load() {
        ui.window().set_size(slint::LogicalSize::new(w.width, w.height));
        ui.window().set_maximized(w.maximized);
    }
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        WindowSize::save(weak.unwrap().window());
        slint::CloseRequestResponse::HideWindow
    });

    let weak = ui.as_weak();
    ui.global::<Frame>().on_drag(move || {
        if left_button_down() {
            // se non riesce la finestra resta dov'è
            weak.unwrap().window().with_winit_window(|w| w.drag_window().ok());
        }
    });
    let weak = ui.as_weak();
    ui.global::<Frame>().on_close(move || weak.unwrap().invoke_close_window());

    let style = player::SubtitleStyle::load();
    let bar = ui.global::<Playback>();
    bar.set_subtitle_size(style.size);
    bar.set_subtitle_color(style.yellow.into());
    bar.set_subtitle_box(style.boxed.into());

    if let Some(s) = jellyfin::load_session() {
        ui.set_server_url(s.server_url.into());
        ui.set_user_name(s.user_name.into());
        ui.set_logged_in(true);
        load_movies(&ui);
    }

    let weak = ui.as_weak();
    ui.on_login(move || {
        let ui = weak.unwrap();
        let server = ui.get_server_url().to_string();
        let user = ui.get_username().to_string();
        let pass = ui.get_password().to_string();
        ui.set_busy(true);
        ui.set_error_text("".into());

        // La rete gira fuori dal thread dell'interfaccia per non bloccarla.
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            let result = jellyfin::login(&server, &user, &pass, &jellyfin::device_id())
                .and_then(|s| jellyfin::save_session(&s).map(|_| s));
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_busy(false);
                match result {
                    Ok(s) => {
                        ui.set_password("".into());
                        ui.set_server_url(s.server_url.into());
                        ui.set_user_name(s.user_name.into());
                        ui.set_logged_in(true);
                        load_movies(&ui);
                    }
                    Err(e) => ui.set_error_text(e.into()),
                }
            });
        });
    });

    let weak = ui.as_weak();
    ui.on_logout(move || {
        if let Some(s) = jellyfin::load_session() {
            std::thread::spawn(move || jellyfin::logout_on_server(&s, &jellyfin::device_id()));
        }
        jellyfin::clear_session();
        let ui = weak.unwrap();
        ui.set_movies(ModelRc::default());
        ui.set_shown(ModelRc::default());
        ui.set_people(ModelRc::default());
        PEOPLE.set(Vec::new());
        COLLECTIONS.set(Vec::new());
        ui.set_collections(ModelRc::default());
        ui.set_rows(ModelRc::default());
        ui.set_genres(ModelRc::default());
        ui.set_filter_rows(ModelRc::default());
        ui.set_main_rows(ModelRc::default());
        ui.set_home_sel(-1);
        ui.set_hero_image(Default::default());
        ui.set_hero_logo(Default::default());
        ui.set_notice("".into());
        ui.set_search(SharedString::new());
        ui.set_detail_open(false);
        ui.set_person_open(false);
        ui.set_logged_in(false);
    });

    let weak = ui.as_weak();
    ui.on_refresh(move || {
        let ui = weak.unwrap();
        ui.set_notice("".into());
        load_movies(&ui);
    });

    ui.on_keep_awake(keep_awake);

    let weak = ui.as_weak();
    ui.on_open_detail(move |id| open_detail(&weak.unwrap(), &id));

    let weak = ui.as_weak();
    ui.on_open_person(move |id| open_person(&weak.unwrap(), &id));

    let weak = ui.as_weak();
    ui.global::<Posters>().on_mark(move |id, played| mark(&weak.unwrap(), &id, played));

    let weak = ui.as_weak();
    ui.global::<Posters>().on_play(move |id, start| weak.unwrap().invoke_play(id, start));

    let weak = ui.as_weak();
    ui.on_open_collection(move |id| open_collection(&weak.unwrap(), &id));

    let weak = ui.as_weak();
    ui.on_open_url(move |url| {
        if let Err(e) = open_url(&url) {
            weak.unwrap().set_notice(e.into());
        }
    });

    // Tasto indietro del mouse: da Slint lo riceverebbe solo l'elemento sotto il cursore.
    let weak = ui.as_weak();
    ui.window().on_winit_window_event(move |_, e| {
        if matches!(e, event::WindowEvent::MouseInput { state: event::ElementState::Pressed, button: event::MouseButton::Back, .. }) {
            weak.unwrap().invoke_go_back();
            return EventResult::PreventDefault;
        }
        EventResult::Propagate
    });

    let video = video::install(&ui);

    // Riproduzione in corso: serve per comandare mpv dalla barra e fermarlo (Esc o chiusura finestra).
    type Current = Rc<RefCell<Option<(player::Control, std::thread::JoinHandle<()>)>>>;
    let current: Current = Default::default();
    let control = {
        let cur = current.clone();
        move || cur.borrow().as_ref().map(|(c, _)| c.clone())
    };

    let weak = ui.as_weak();
    let cur = current.clone();
    ui.on_play(move |id, start| {
        let ui = weak.unwrap();
        if ui.get_playing() {
            return;
        }
        let Some(s) = jellyfin::load_session() else { return };
        if let Err(e) = &video {
            return ui.set_notice(format!("La scheda video non riesce a mostrare il film: {e}").into());
        }
        let start = start as f64;
        let header = format!(r#"Authorization: MediaBrowser Token="{}""#, s.token);
        // Versione scelta nella scheda: vale anche se poi il film riparte dalla home.
        let detail = ui.get_detail();
        let version = detail.versions.row_data(ui.get_detail_version() as usize).filter(|_| detail.id == id).map(|v| v.id);
        let version = version.unwrap_or_default().to_string();
        let player = match player::start(&jellyfin::stream_url(&s, &id, &version), &header, start, &subtitle_style(&ui)) {
            Ok(p) => p,
            Err(e) => return ui.set_notice(e.into()),
        };
        // La barra parte con quello che si sa già del film; il resto arriva dal server e da mpv.
        let known = find_movie(&ui, &id).unwrap_or_default();
        let bar = ui.global::<Playback>();
        bar.set_title(known.title);
        bar.set_meta(known.year);
        bar.set_overview("".into());
        bar.set_position(start as f32);
        bar.set_duration(known.duration);
        bar.set_paused(false);
        bar.set_loading(true);
        bar.set_error("".into());
        bar.set_view("no".into());
        bar.set_picture("".into());
        bar.set_decoder("".into());
        bar.set_dropped(0);
        PREVIEWS.set(None);
        bar.set_preview_ratio(0.0);
        bar.set_audio_delay(0.0);
        bar.set_subtitle_delay(0.0);
        // capitoli e tracce del film di prima
        show_change(&ui, player::Change::Chapters(Vec::new()));
        show_change(&ui, player::Change::Tracks { audio: Default::default(), subtitles: Default::default() });
        ui.set_notice("".into());
        ui.set_playing(true);
        let control = player.control();
        let id = id.to_string();
        let weak = ui.as_weak();
        let thread = std::thread::spawn(move || {
            let dev = jellyfin::device_id();
            let report = |secs: f64, event: &str| {
                jellyfin::report_playback(&s, &dev, &id, (secs * TICKS_PER_SEC) as i64, event)
            };
            let show = |change| {
                let _ = weak.upgrade_in_event_loop(move |ui| show_change(&ui, change));
            };
            let (add_subtitle, subtitles) = mpsc::channel();
            let (progress, positions) = mpsc::channel();
            let (pos, end) = std::thread::scope(|scope| {
                // Le richieste al server stanno in un altro thread: se tarda, barra e chiusura rispondono lo stesso.
                let (s, dev, id, version, weak, report) = (&s, &dev, &id, &version, &weak, &report);
                scope.spawn(move || {
                    let _ = report(start, "");
                    // Senza risposta si guarda il film senza trama e sottotitoli esterni.
                    if let Ok(mut it) = jellyfin::item(s, dev, id) {
                        it.choose(version);
                        let (meta, overview) = (meta(&it), it.overview.clone().unwrap_or_default());
                        let picture = details::picture(&it);
                        let previews = it.previews().map(|t| (s.clone(), id.clone(), it.media_sources[0].id.clone(), t.clone()));
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            if let Some((s, id, version, t)) = previews {
                                start_previews(&ui, s, id, version, t);
                            }
                            ui.global::<Playback>().set_meta(meta.into());
                            ui.global::<Playback>().set_overview(overview.into());
                            ui.global::<Playback>().set_picture(picture.into());
                        });
                        for subtitle in jellyfin::external_subtitles(s, &it) {
                            let _ = add_subtitle.send(subtitle);
                        }
                    }
                    // Avanzamento periodico: se il programma si chiude male la posizione non va persa.
                    while let Ok(pos) = positions.recv() {
                        // dopo un ritardo conta solo l'ultima
                        let _ = report(positions.try_iter().last().unwrap_or(pos), "/Progress");
                    }
                });
                let (pos, end) = player.wait(subtitles, progress, show);
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    if end == End::Finished {
                        // shortcut: la scheda si apre dopo la risposta del server (film segnato come visto); se non risponde si aspetta il timeout
                        return ui.global::<Playback>().set_loading(true);
                    }
                    leave_player(&ui);
                    if end == End::NoVideo {
                        ui.set_notice("La scheda video non riesce a mostrare il film".into());
                    }
                });
                (pos, end)
            });
            let saved = report(pos, "/Stopped").and_then(|_| jellyfin::item(&s, &dev, &id));
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if end == End::Finished {
                    leave_player(&ui);
                    ui.set_person_open(false);
                    open_detail(&ui, &id);
                }
                match saved {
                    Ok(it) => {
                        // posizione, "Continua a guardare" e banner cambiano insieme
                        load_movies(&ui);
                        let fresh = to_movie(&it);
                        // `load_movies` rifà solo la home: profilo, collezione e film simili restano aperti sotto
                        update_cards(&ui, &id, |m| {
                            m.position = fresh.position;
                            m.played = fresh.played;
                        });
                        let mut d = ui.get_detail();
                        if d.id == id.as_str() {
                            d.position = fresh.position;
                            d.resume = resume_label(fresh.position);
                            ui.set_detail(d);
                        }
                    }
                    Err(e) if end != End::NoVideo => ui.set_notice(format!("Punto di ripresa non salvato: {e}").into()),
                    Err(_) => {}
                }
            });
        });
        *cur.borrow_mut() = Some((control, thread));
    });

    // Esc: prima esce dallo schermo intero, poi chiude il film.
    let weak = ui.as_weak();
    let ctl = control.clone();
    ui.on_stop(move || {
        let ui = weak.unwrap();
        if ui.window().is_fullscreen() {
            ui.window().set_fullscreen(false);
        } else if let Some(c) = ctl() {
            c.quit();
        }
    });

    let weak = ui.as_weak();
    ui.on_search_changed(move || {
        let ui = weak.unwrap();
        if let Some(shown) = ui.get_shown().as_any().downcast_ref::<Shown>() {
            shown.reset();
        }
        search_people(&ui);
    });

    // Pulsante Indietro del player: si torna alla libreria, non alla scheda.
    let weak = ui.as_weak();
    let ctl = control.clone();
    ui.on_back_home(move || {
        let ui = weak.unwrap();
        ui.set_detail_open(false);
        ui.set_person_open(false);
        if let Some(c) = ctl() {
            c.quit();
        }
    });

    let weak = ui.as_weak();
    ui.on_toggle_fullscreen(move || {
        let w = weak.unwrap();
        w.window().set_fullscreen(!w.window().is_fullscreen());
    });

    let ctl = control.clone();
    ui.global::<Playback>().on_command(move |args| {
        if let Some(c) = ctl() {
            let args: Vec<SharedString> = args.iter().collect();
            c.command(&args.iter().map(SharedString::as_str).collect::<Vec<_>>());
        }
    });

    let weak = ui.as_weak();
    let ctl = control.clone();
    ui.global::<Playback>().on_subtitle_style_changed(move || {
        let style = subtitle_style(&weak.unwrap());
        style.save();
        if let Some(c) = ctl() {
            for (name, value) in style.options() {
                c.command(&["set", name, value]);
            }
        }
    });

    ui.global::<Playback>().on_preview_at(|seconds| {
        PREVIEWS.with_borrow(|tx| tx.as_ref().map(|tx| tx.send(seconds)));
    });

    let weak = ui.as_weak();
    ui.global::<Playback>().on_chapter_at(move |seconds| {
        let chapters = weak.unwrap().global::<Playback>().get_chapters();
        chapters.iter().take_while(|c| c.time <= seconds).count() as i32 - 1
    });

    let result = ui.run();
    // Chiusura durante un film: si ferma mpv e si aspetta il salvataggio del punto di ripresa.
    if let Some((c, thread)) = current.take() {
        c.quit();
        let _ = thread.join();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn anno_e_durata_solo_se_noti() {
        let text = |json: &str| year_and_duration(&serde_json::from_str(json).unwrap());
        assert_eq!(text(r#"{"Id":"1","Name":"A","ProductionYear":1999,"RunTimeTicks":83670260000}"#), "1999  ·  2 h 19 min");
        assert_eq!(text(r#"{"Id":"1","Name":"A","ProductionYear":1999}"#), "1999");
        assert_eq!(text(r#"{"Id":"1","Name":"A","RunTimeTicks":0}"#), "");
    }

    /// Server finto con tre collezioni da due film: la seconda dà errore, la terza risponde dopo `slow`.
    fn fake_collections(slow: Duration) -> jellyfin::Session {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server_url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut c in listener.incoming().flatten() {
                let mut buf = [0; 4096];
                let n = c.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, body) = if req.contains("IncludeItemTypes=BoxSet") {
                    ("200 OK", r#"{"Items":[{"Id":"c1","Name":"Uno"},{"Id":"c2","Name":"Due"},{"Id":"c3","Name":"Tre"}]}"#)
                } else if req.contains("ParentId=c2") {
                    ("500 Internal Server Error", "")
                } else {
                    if req.contains("ParentId=c3") {
                        std::thread::sleep(slow);
                    }
                    ("200 OK", r#"{"Items":[{"Id":"a","Name":"A"},{"Id":"b","Name":"B"}]}"#)
                };
                let _ = write!(
                    c,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        jellyfin::Session { server_url, user_id: "u1".into(), user_name: "U".into(), token: "t".into() }
    }

    #[test]
    fn collezioni_arrivate_restano_con_errori_e_attese() {
        let film = |id: &str| serde_json::from_str(&format!(r#"{{"Id":"{id}","Name":"{id}"}}"#)).unwrap();
        let library: Vec<jellyfin::Item> = vec![film("a"), film("b")];
        let names = |v: Vec<details::Collection>| v.into_iter().map(|c| c.info.name).collect::<Vec<_>>();

        let (found, error) = load_collections(&fake_collections(Duration::ZERO), "dev1", &library, Duration::from_secs(10));
        assert_eq!(names(found), ["Uno", "Tre"]);
        assert!(error.unwrap().contains("500"));

        // la terza non arriva in tempo: non si aspetta oltre
        let slow = fake_collections(Duration::from_secs(5));
        let start = Instant::now();
        let (found, error) = load_collections(&slow, "dev1", &library, Duration::from_secs(1));
        assert_eq!(names(found), ["Uno"]);
        assert_eq!(error.unwrap(), jellyfin::NO_ANSWER);
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
