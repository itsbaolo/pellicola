fn main() {
    // Tema scuro fisso: l'app ha i suoi colori, i widget standard non devono seguire il tema di Windows.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("compilazione interfaccia Slint");
    // Icona e nome dell'exe in Windows; quella della finestra aperta è in `ui/app.slint`.
    println!("cargo:rerun-if-changed=ui/icona.ico");
    winresource::WindowsResource::new()
        .set_icon("ui/icona.ico")
        .set("FileDescription", "Pellicola")
        .set("ProductName", "Pellicola")
        .compile()
        .expect("icona dell'exe");
}
