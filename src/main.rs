// Nasconde la finestra del terminale nelle build di rilascio.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod jellyfin;
mod player;

use jellyfin::TICKS_PER_SEC;
use slint::{Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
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
    }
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
                ui.set_movies(ModelRc::new(VecModel::from(items.iter().map(to_movie).collect::<Vec<_>>())));
            }
            Err(e) => ui.set_status(e.into()),
        });
        for id in ids {
            // Film senza locandina: resta il riquadro grigio.
            let Ok(bytes) = jellyfin::poster(&s, &dev, &id) else { continue };
            let Ok(img) = image::load_from_memory(&bytes) else { continue };
            let img = img.to_rgb8();
            let buf = SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height());
            let sent = weak.upgrade_in_event_loop(move |ui| {
                update_movie(&ui, &id, |m| m.poster = slint::Image::from_rgb8(buf));
            });
            if sent.is_err() {
                break; // finestra chiusa
            }
        }
    });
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
        ui.set_logged_in(false);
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
    ui.on_play(move |i| {
        let ui = weak.unwrap();
        if ui.get_playing() {
            return;
        }
        let (Some(s), Some(m)) = (jellyfin::load_session(), ui.get_movies().row_data(i as usize)) else { return };
        let Some(wid) = hwnd(&ui) else {
            ui.set_status("Finestra non pronta per il video".into());
            return;
        };
        let start = m.position as f64;
        let header = format!(r#"Authorization: MediaBrowser Token="{}""#, s.token);
        let player = match player::start(&jellyfin::stream_url(&s, &m.id), &header, start, wid) {
            Ok(p) => p,
            Err(e) => return ui.set_status(e.into()),
        };
        ui.set_playing(true);
        let control = player.control();
        let id = m.id.to_string();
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
                    (Err(e), _) => ui.set_status(e.into()),
                    (Ok(_), Err(e)) => ui.set_status(format!("Punto di ripresa non salvato: {e}").into()),
                    (Ok(_), Ok(it)) => {
                        let fresh = to_movie(&it);
                        update_movie(&ui, &id, |m| {
                            m.position = fresh.position;
                            m.duration = fresh.duration;
                        });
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
