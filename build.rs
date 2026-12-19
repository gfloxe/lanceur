// Met le logo dans lanceur.exe : icône de l'Explorateur, du bureau et de la barre des tâches.
fn main() {
    println!("cargo:rerun-if-changed=assets/lanceur.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new().set_icon("assets/lanceur.ico").compile().expect("icône de l'exe");
    }
}
