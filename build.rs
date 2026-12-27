fn main() {
    // Keep the VERSION file and Cargo.toml version in sync (build fails otherwise).
    let version = std::fs::read_to_string("VERSION")
        .expect("cannot read VERSION")
        .trim()
        .to_string();
    let cargo_version = std::env::var("CARGO_PKG_VERSION").unwrap();
    assert_eq!(
        version, cargo_version,
        "VERSION ({version}) != Cargo.toml version ({cargo_version}) — align both"
    );
    println!("cargo:rerun-if-changed=VERSION");
}
