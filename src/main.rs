// Nasconde la finestra del terminale nelle build di rilascio.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod details;
mod jellyfin;
mod player;

use jellyfin::TICKS_PER_SEC;
use slint::{Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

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
        search: details::search_key(it).into(),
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

fn update_movie(ui: &AppWindow, id: &str, f: impl FnOnce(&mut Movie)) {
    let model = ui.get_movies();
    for i in 0..model.row_count() {
        if let Some(mut m) = model.row_data(i).filter(|m| m.id == id) {
            f(&mut m);
            model.set_row_data(i, m);
            return;
        }
    }
}

/// JPEG -> pixel pronti per Slint; l'Image vera si crea nel thread dell'interfaccia.
fn decode(bytes: &[u8]) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    let img = image::load_from_memory(bytes).ok()?.to_rgb8();
    Some(SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height()))
}

fn resume_label(position: f32) -> SharedString {
    if position > 0.0 { format!("Riprendi da {}", details::clock(position as f64)).into() } else { SharedString::new() }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// Completa la scheda con i dati del singolo film.
fn fill_detail(d: &mut Detail, it: &jellyfin::Item) {
    let m = to_movie(it);
    let meta = [m.year.to_string(), details::duration(it.run_time_ticks), details::certification(it.official_rating.as_deref())];
    let (trailer_url, trailer_search) = details::trailer(it);
    d.title = m.title;
    d.meta = meta.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ·  ").into();
    d.rating = it.community_rating.map(|r| format!("{r:.1}").replace('.', ",")).unwrap_or_default().into();
    d.critic = it.critic_rating.map(|c| format!("{c:.0}%")).unwrap_or_default().into();
    d.genres = model(it.genres.iter().map(SharedString::from).collect());
    d.tagline = it.taglines.first().cloned().unwrap_or_default().into();
    d.overview = it.overview.clone().unwrap_or_default().into();
    d.position = m.position;
    d.resume = resume_label(m.position);
    d.trailer_url = trailer_url.into();
    d.trailer_search = trailer_search;
    d.facts = model(details::facts(it).into_iter().map(|(label, value)| Fact { label: label.into(), value: value.into() }).collect());
    d.loading = false;
}

/// Scarica l'elenco dei film e poi, una alla volta, le locandine.
fn load_movies(ui: &AppWindow) {
    let Some(s) = jellyfin::load_session() else { return };
    ui.set_status("Caricamento...".into());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let dev = jellyfin::device_id();
        let items = jellyfin::movies(&s, &dev);
        let ids: Vec<String> = items.iter().flatten().map(|m| m.id.clone()).collect();
        let _ = weak.upgrade_in_event_loop(move |ui| match items {
            Ok(items) => {
                ui.set_status(format!("{} film", items.len()).into());
                let all = model(items.iter().map(to_movie).collect());
                ui.set_shown(shown_model(&ui, all.clone()));
                ui.set_movies(all);
            }
            Err(e) => ui.set_status(e.into()),
        });
        for id in ids {
            // Film senza locandina: resta il riquadro con il titolo.
            let Some(buf) = jellyfin::image(&s, &dev, &id, "Primary", 240).ok().and_then(|b| decode(&b)) else { continue };
            let sent = weak.upgrade_in_event_loop(move |ui| {
                update_movie(&ui, &id, |m| m.poster = slint::Image::from_rgb8(buf));
            });
            if sent.is_err() {
                break; // finestra chiusa
            }
        }
    });
}

/// Apre la scheda subito con i dati della griglia, poi la completa dal server.
fn open_detail(ui: &AppWindow, id: &str) {
    let Some(s) = jellyfin::load_session() else { return };
    let base = find_movie(ui, id).unwrap_or_default();
    ui.set_detail(Detail {
        id: id.into(),
        title: base.title,
        meta: base.year,
        poster: base.poster,
        position: base.position,
        resume: resume_label(base.position),
        loading: true,
        ..Default::default()
    });
    ui.set_similar(ModelRc::default());
    ui.set_notice("".into());
    ui.set_detail_open(true);

    let id = id.to_string();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let dev = jellyfin::device_id();
        let item = jellyfin::item(&s, &dev, &id);
        let similar = jellyfin::similar(&s, &dev, &id).unwrap_or_default();
        let poster = jellyfin::image(&s, &dev, &id, "Primary", 460).ok().and_then(|b| decode(&b));
        let backdrop = jellyfin::image(&s, &dev, &id, "Backdrop", 1280).ok().and_then(|b| decode(&b));
        let _ = weak.upgrade_in_event_loop(move |ui| {
            // Nel frattempo si è aperto un altro film.
            let mut d = ui.get_detail();
            if d.id != id.as_str() {
                return;
            }
            match item {
                Ok(it) => fill_detail(&mut d, &it),
                Err(e) => {
                    d.loading = false;
                    ui.set_notice(e.into());
                }
            }
            if let Some(p) = poster {
                d.poster = slint::Image::from_rgb8(p);
            }
            if let Some(b) = backdrop {
                d.backdrop = slint::Image::from_rgb8(b);
            }
            ui.set_detail(d);
            // Le locandine dei simili si prendono dalla griglia, già scaricate.
            let similar: Vec<Movie> = similar
                .iter()
                .map(|it| Movie { poster: find_movie(&ui, &it.id).map(|m| m.poster).unwrap_or_default(), ..to_movie(it) })
                .collect();
            ui.set_similar(model(similar));
        });
    });
}

/// Apre il trailer nel browser. L'indirizzo arriva dai metadati del server: si accetta solo https.
fn open_url(url: &str) -> Result<(), String> {
    let u = reqwest::Url::parse(url).map_err(|_| "Indirizzo del trailer non valido".to_string())?;
    if u.scheme() != "https" {
        return Err("Indirizzo del trailer non valido".into());
    }
    std::process::Command::new("explorer")
        .arg(u.as_str())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Impossibile aprire il browser: {e}"))
}

fn hwnd(ui: &AppWindow) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match ui.window().window_handle().window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;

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
        ui.set_search(SharedString::new());
        ui.set_detail_open(false);
        ui.set_logged_in(false);
    });

    let weak = ui.as_weak();
    ui.on_open_detail(move |id| open_detail(&weak.unwrap(), &id));

    let weak = ui.as_weak();
    ui.on_open_url(move |url| {
        if let Err(e) = open_url(&url) {
            weak.unwrap().set_notice(e.into());
        }
    });

    // Riproduzione in corso: serve per inoltrare l'input a mpv e fermarlo (Esc o chiusura finestra).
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
        let Some(wid) = hwnd(&ui) else {
            ui.set_notice("Finestra non pronta per il video".into());
            return;
        };
        let start = start as f64;
        let header = format!(r#"Authorization: MediaBrowser Token="{}""#, s.token);
        let player = match player::start(&jellyfin::stream_url(&s, &id), &header, start, wid) {
            Ok(p) => p,
            Err(e) => return ui.set_notice(e.into()),
        };
        ui.set_notice("".into());
        ui.set_playing(true);
        let control = player.control();
        let id = id.to_string();
        let weak = ui.as_weak();
        let thread = std::thread::spawn(move || {
            let dev = jellyfin::device_id();
            let ticks = |secs: f64| (secs * TICKS_PER_SEC) as i64;
            let _ = jellyfin::report_playback(&s, &dev, &id, ticks(start), "");
            // Senza risposta si guarda il film senza sottotitoli esterni.
            let subtitles = jellyfin::item(&s, &dev, &id)
                .map(|it| jellyfin::external_subtitles(&s, &it))
                .unwrap_or_default();
            // Avanzamento periodico: se il programma si chiude male la posizione non va persa.
            let result = player.wait(&subtitles, |pos| {
                let _ = jellyfin::report_playback(&s, &dev, &id, ticks(pos), "/Progress");
            });
            // Se il film non parte non si tocca il punto di ripresa salvato.
            let pos = *result.as_ref().unwrap_or(&start);
            let saved = jellyfin::report_playback(&s, &dev, &id, ticks(pos), "/Stopped")
                .and_then(|_| jellyfin::item(&s, &dev, &id));
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_playing(false);
                ui.window().set_fullscreen(false);
                match (result, saved) {
                    (Err(e), _) => ui.set_notice(e.into()),
                    (Ok(_), Err(e)) => ui.set_notice(format!("Punto di ripresa non salvato: {e}").into()),
                    (Ok(_), Ok(it)) => {
                        let fresh = to_movie(&it);
                        update_movie(&ui, &id, |m| {
                            m.position = fresh.position;
                            m.duration = fresh.duration;
                        });
                        let mut d = ui.get_detail();
                        if d.id == id.as_str() {
                            d.position = fresh.position;
                            d.resume = resume_label(fresh.position);
                            ui.set_detail(d);
                        }
                    }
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
    });

    // Pulsante Indietro del player: si torna alla libreria, non alla scheda.
    let weak = ui.as_weak();
    let ctl = control.clone();
    ui.on_back_home(move || {
        let ui = weak.unwrap();
        ui.set_detail_open(false);
        if let Some(c) = ctl() {
            c.quit();
        }
    });

    // Il pulsante lo disegna mpv sopra il video, in pixel fisici della finestra.
    let weak = ui.as_weak();
    let ctl = control.clone();
    ui.on_back_overlay(move |show, x, y, w, h| {
        let Some(c) = ctl() else { return };
        if !show {
            c.command(&["osd-overlay", "1", "none", ""]);
            return;
        }
        let ui = weak.unwrap();
        let (s, size) = (ui.window().scale_factor(), ui.window().size());
        let ass = player::back_button_ass(x * s, y * s, w * s, h * s);
        c.command(&["osd-overlay", "1", "ass-events", &ass, &size.width.to_string(), &size.height.to_string()]);
    });

    let weak = ui.as_weak();
    ui.on_toggle_fullscreen(move || {
        let w = weak.unwrap();
        w.window().set_fullscreen(!w.window().is_fullscreen());
    });

    let ctl = control.clone();
    ui.on_mpv_key(move |text, ctrl, alt, shift| {
        match (ctl(), player::key_name(&text, ctrl, alt, shift)) {
            (Some(c), Some(key)) => {
                c.command(&["keypress", &key]);
                true
            }
            _ => false,
        }
    });

    // mpv vuole pixel fisici, Slint dà pixel logici.
    let weak = ui.as_weak();
    let ctl = control.clone();
    ui.on_mpv_mouse(move |x, y| {
        if let Some(c) = ctl() {
            let scale = weak.unwrap().window().scale_factor();
            c.command(&["mouse", &((x * scale) as i32).to_string(), &((y * scale) as i32).to_string()]);
        }
    });

    let ctl = control.clone();
    ui.on_mpv_input(move |cmd, key| {
        if let Some(c) = ctl() {
            c.command(&[&cmd, &key]);
        }
    });

    let result = ui.run();
    // Chiusura durante un film: si ferma mpv e si aspetta il salvataggio del punto di ripresa.
    if let Some((c, thread)) = current.take() {
        c.quit();
        let _ = thread.join();
    }
    result
}
