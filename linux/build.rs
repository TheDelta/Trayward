//! The app's version for the Linux app: the root Cargo.toml's, the one version there is
//! (Prepare release raises it); this crate's own is never published. As `TRAYWARD_VERSION`.

fn main() {
    println!("cargo:rerun-if-changed=../Cargo.toml");
    let root = std::fs::read_to_string("../Cargo.toml").unwrap_or_default();
    // The first `version = "…"` is the package's: it comes before any dependency's table.
    let version = root
        .lines()
        .find_map(|l| l.strip_prefix("version = \""))
        .and_then(|rest| rest.split('"').next())
        .unwrap_or("0.0.0");
    println!("cargo:rustc-env=TRAYWARD_VERSION={version}");
}
