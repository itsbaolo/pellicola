// Nasconde la finestra del terminale nelle build di rilascio.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod jellyfin;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;

    if let Some(s) = jellyfin::load_session() {
        ui.set_server_url(s.server_url.into());
        ui.set_user_name(s.user_name.into());
        ui.set_logged_in(true);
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
        weak.unwrap().set_logged_in(false);
    });

    ui.run()
}
