use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::Result;

const PLUGIN_BINARY: &str = "oxitrace-kicad-plugin";
const DAEMON_BINARY: &str = "oxt";

pub fn package_kicad(root: &Path) -> Result<()> {
    let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(root)
        .args([
            "build",
            "--release",
            "-p",
            "oxitrace-kicad-plugin",
            "-p",
            "oxitrace-cli",
        ])
        .status()?;

    if !status.success() {
        return Err(format!("cargo build failed ({status})").into());
    }

    let release = root.join("target/release");
    let out = root.join("target/kicad-plugin/oxitrace");

    if out.exists() {
        fs::remove_dir_all(&out)?;
    }

    fs::create_dir_all(&out)?;

    let suffix = std::env::consts::EXE_SUFFIX;

    for binary in [PLUGIN_BINARY, DAEMON_BINARY] {
        let name = format!("{binary}{suffix}");
        fs::copy(release.join(&name), out.join(&name))?;
    }

    let manifest = fs::read(root.join("crates/kicad-plugin/plugin.json"))?;
    let mut manifest: Value = serde_json::from_slice(&manifest)?;

    for action in manifest["actions"].as_array_mut().into_iter().flatten() {
        action["entrypoint"] = Value::String(format!("{PLUGIN_BINARY}{suffix}"));
    }

    fs::write(
        out.join("plugin.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    println!("{}", out.display());

    Ok(())
}
