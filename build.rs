fn main() {
    // Tema scuro fisso: l'app ha i suoi colori, i widget standard non devono seguire il tema di Windows.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("compilazione interfaccia Slint");
}
