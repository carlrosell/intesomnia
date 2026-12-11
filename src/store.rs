//! Loading and saving the workspace as JSON in the user's data directory.

use std::path::PathBuf;

use anyhow::{Context as _, Result};

use crate::model::Workspace;

/// `~/.local/share/intesomnia/workspace.json` on Linux,
/// `~/Library/Application Support/intesomnia/workspace.json` on macOS.
/// `INTESOMNIA_DATA_DIR` overrides the directory.
pub fn workspace_path() -> PathBuf {
    let dir = std::env::var_os("INTESOMNIA_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::data_dir().map(|d| d.join("intesomnia")))
        .unwrap_or_else(|| PathBuf::from(".intesomnia"));
    dir.join("workspace.json")
}

pub fn load() -> Workspace {
    let path = workspace_path();
    match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<Workspace>(&bytes) {
            Ok(workspace) => workspace,
            Err(err) => {
                // Keep the unreadable file instead of overwriting it.
                let backup = path.with_extension("json.bak");
                let _ = std::fs::copy(&path, &backup);
                eprintln!(
                    "intesomnia: could not read {}: {err}; saved a copy to {}",
                    path.display(),
                    backup.display()
                );
                Workspace::sample()
            }
        },
        Err(_) => Workspace::sample(),
    }
}

pub fn save(workspace: &Workspace) -> Result<()> {
    let path = workspace_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    let json = serde_json::to_vec_pretty(workspace)?;
    // Write atomically so a crash cannot leave a half-written workspace.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("replace {}", path.display()))?;
    Ok(())
}
