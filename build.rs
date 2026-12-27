fn main() {
    // VERSION-Datei und Cargo.toml-version synchron halten (Build schlägt sonst fehl).
    let version = std::fs::read_to_string("VERSION")
        .expect("VERSION nicht lesbar")
        .trim()
        .to_string();
    let cargo_version = std::env::var("CARGO_PKG_VERSION").unwrap();
    assert_eq!(
        version, cargo_version,
        "VERSION ({version}) != Cargo.toml-version ({cargo_version}) — beide angleichen"
    );
    println!("cargo:rerun-if-changed=VERSION");
}
