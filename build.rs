//! Embeds the icon, the manifest and the version info. The version comes
//! from Cargo.toml only: res/app.rc and res/app.manifest are templates.
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=res/icon.ico");

    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let mut parts: Vec<u32> = version
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    parts.resize(4, 0);
    let commas = parts
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let dotted = parts
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".");

    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // rc.exe accepts forward slashes, which need no escaping in its strings.
    let slashes = |p: PathBuf| p.display().to_string().replace('\\', "/");

    let manifest = std::fs::read_to_string(root.join("res/app.manifest"))
        .unwrap()
        .replacen(
            r#"name="Panes" version="1.0.0.0""#,
            &format!(r#"name="Panes" version="{dotted}""#),
            1,
        );
    let manifest_path = out.join("app.manifest");
    std::fs::write(&manifest_path, manifest).unwrap();

    let rc = std::fs::read_to_string(root.join("res/app.rc"))
        .unwrap()
        .replace("@RES@", &slashes(root.join("res")))
        .replace("@MANIFEST@", &slashes(manifest_path))
        .replace("@VERSION_COMMAS@", &commas)
        .replace("@VERSION@", &version);
    let rc_path = out.join("app.rc");
    std::fs::write(&rc_path, rc).unwrap();

    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
