fn main() {
    // spec://vibe#gui-redesign — one main window + compact player; Russian
    // catalogue bundled from lang/ru/LC_MESSAGES/dh-vibe.po (@tr in .slint).
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .with_bundled_translations("lang")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    println!("cargo:rerun-if-changed=lang/ru/LC_MESSAGES/dh-vibe.po");
    // spec://vibe#about — short commit for the About panel, if git is available
    if let Ok(out) = std::process::Command::new("git").args(["describe", "--always", "--dirty"]).output() {
        if out.status.success() {
            let c = String::from_utf8_lossy(&out.stdout).trim().to_string();
            println!("cargo:rustc-env=IRIDIUM_COMMIT={c}");
        }
    }
    if let Err(e) = slint_build::compile_with_config("ui/app.slint", config) {
        // build scripts may fail loudly; this is not production runtime code
        println!("cargo:warning=Slint compilation failed: {e}");
        std::process::exit(1);
    }
}
