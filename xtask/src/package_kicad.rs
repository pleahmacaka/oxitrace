use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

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

    let release = match std::env::var("CARGO_BUILD_TARGET") {
        Ok(triple) => root.join("target").join(triple).join("release"),
        Err(_) => root.join("target/release"),
    };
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

    let pcm = root.join("target/kicad-plugin/pcm");

    if pcm.exists() {
        fs::remove_dir_all(&pcm)?;
    }

    fs::create_dir_all(pcm.join("plugins"))?;

    for entry in fs::read_dir(&out)? {
        let entry = entry?;
        fs::copy(entry.path(), pcm.join("plugins").join(entry.file_name()))?;
    }

    fs::write(
        pcm.join("metadata.json"),
        serde_json::to_vec_pretty(&pcm_metadata(&manifest))?,
    )?;
    println!("{}", pcm.display());

    Ok(())
}

fn pcm_metadata(manifest: &Value) -> Value {
    let version =
        std::env::var("OXITRACE_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string());

    json!({
        "$schema": "https://go.kicad.org/pcm/schemas/v1",
        "name": "oxitrace autorouter",
        "description": manifest["description"],
        "description_full": "Autoroutes the open board with oxitrace, a fast Freerouting-compatible autorouter, and commits the tracks and vias back to KiCad.",
        "identifier": manifest["identifier"],
        "type": "plugin",
        "author": { "name": "oxitrace" },
        "license": "GPL-3.0",
        "resources": {},
        "versions": [{
            "version": version,
            "status": "stable",
            "kicad_version": "9.0",
            "platforms": [std::env::consts::OS],
        }],
    })
}
