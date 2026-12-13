//! In-app updates from GitHub Releases.
//!
//! A check asks GitHub for the latest release: once a day at launch, or when
//! asked. On macOS, installing downloads the release's zip, unpacks it next to
//! the running app, and replaces the app only if the new copy is signed by our
//! Developer ID team with our bundle identifier and has the expected version.
//! Then the app reopens. On Linux the update dialog links to the download
//! instead. Nothing else is sent anywhere.
//!
//! Testing aids: `INTESOMNIA_UPDATE_URL` replaces the GitHub API URL (and then
//! allows `file://` URLs), `INTESOMNIA_TEST_VERSION` pretends to be another
//! version, and `INTESOMNIA_TEST_UPDATE=check|manual|install` checks at launch
//! (`manual` as if asked, `install` also installs what it finds).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

const LATEST_URL: &str = "https://api.github.com/repos/carlrosell/intesomnia/releases/latest";
const BUNDLE_ID: &str = "com.intesomnia.app";
const TEAM_ID: &str = "8JSX675783";
/// Whether the app can install an update itself (only the signed Mac app can).
pub const CAN_INSTALL: bool = cfg!(target_os = "macos");
/// Automatic checks run at most this often.
const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// The release page, for "What's new" and downloads on Linux.
    pub page: String,
    pub asset_url: String,
    pub asset_size: u64,
}

/// The running version.
pub fn current_version() -> String {
    std::env::var("INTESOMNIA_TEST_VERSION")
        .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string())
}

/// True when `a` is a later version than `b` ("0.10.0" > "0.9.2").
pub fn newer(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim()
            .trim_start_matches('v')
            .split(['.', '-', '+'])
            .take(3)
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    parse(a) > parse(b)
}

// --- preferences ----------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Prefs {
    #[serde(default = "yes")]
    pub check_daily: bool,
    /// Unix time of the last successful check.
    #[serde(default)]
    pub last_check: u64,
}

fn yes() -> bool {
    true
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            check_daily: true,
            last_check: 0,
        }
    }
}

impl Prefs {
    pub fn check_due(&self) -> bool {
        self.check_daily && now().saturating_sub(self.last_check) >= CHECK_EVERY_SECS
    }
}

fn prefs_path() -> PathBuf {
    crate::store::data_dir().join("updates.json")
}

pub fn load_prefs() -> Prefs {
    std::fs::read(prefs_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_prefs(prefs: &Prefs) {
    let path = prefs_path();
    let result = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, serde_json::to_vec_pretty(prefs).unwrap_or_default()));
    if let Err(err) = result {
        eprintln!("intesomnia: could not save {}: {err}", path.display());
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// --- checking -------------------------------------------------------------

fn api_url() -> String {
    std::env::var("INTESOMNIA_UPDATE_URL").unwrap_or_else(|_| LATEST_URL.to_string())
}

fn testing() -> bool {
    std::env::var_os("INTESOMNIA_UPDATE_URL").is_some()
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .user_agent(concat!("Intesomnia/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .build()?)
}

/// The latest release that is newer than this one and has a download for this
/// system, if there is one.
pub fn check() -> Result<Option<Release>> {
    let url = api_url();
    let body = match url.strip_prefix("file://").filter(|_| testing()) {
        Some(path) => std::fs::read(path).with_context(|| format!("read {path}"))?,
        None => crate::http::block_on(async {
            let response = client()?
                .get(&url)
                .header("Accept", "application/vnd.github+json")
                .timeout(Duration::from_secs(20))
                .send()
                .await?
                .error_for_status()?;
            anyhow::Ok(response.bytes().await?.to_vec())
        })
        .map_err(|err| anyhow!("Couldn't check for updates: {err:#}"))?,
    };
    let json: serde_json::Value =
        serde_json::from_slice(&body).context("Couldn't read the latest release")?;
    Ok(parse_release(&json).filter(|r| newer(&r.version, &current_version())))
}

fn parse_release(v: &serde_json::Value) -> Option<Release> {
    if v.get("draft").and_then(|d| d.as_bool()) == Some(true) {
        return None;
    }
    let version = v
        .get("tag_name")?
        .as_str()?
        .trim_start_matches('v')
        .to_string();
    let suffix = asset_suffix()?;
    let asset = v.get("assets")?.as_array()?.iter().find(|a| {
        a.get("name")
            .and_then(|n| n.as_str())
            .is_some_and(|n| n.ends_with(suffix))
    })?;
    Some(Release {
        version,
        page: v
            .get("html_url")
            .and_then(|u| u.as_str())
            .unwrap_or_default()
            .to_string(),
        asset_url: asset.get("browser_download_url")?.as_str()?.to_string(),
        asset_size: asset.get("size").and_then(|s| s.as_u64()).unwrap_or(0),
    })
}

/// How this system's download ends, as named by the packaging scripts.
fn asset_suffix() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("-macos-arm64.zip")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("-linux-x86_64.tar.gz")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("-linux-arm64.tar.gz")
    } else {
        None
    }
}

// --- installing (macOS) ---------------------------------------------------

/// Download, verify and put `release` in place of the running app. `done`
/// counts downloaded bytes; `verifying` is called once the download is in.
/// Returns the app bundle to reopen.
pub fn install(release: &Release, done: &AtomicU64, verifying: impl Fn()) -> Result<PathBuf> {
    if !CAN_INSTALL {
        bail!("Download the new version from the release page instead.");
    }
    let app = current_bundle()?;
    let dir = app.parent().unwrap_or(Path::new("/"));
    let zip = std::env::temp_dir().join(format!("Intesomnia-{}-update.zip", release.version));
    download(&release.asset_url, &zip, done)?;
    verifying();
    // Unpack next to the app, so the swap is two renames on one volume.
    // Leftovers from an interrupted attempt go first.
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(".Intesomnia-update-")
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let staging = dir.join(format!(".Intesomnia-update-{}", std::process::id()));
    let result = unpack_and_swap(release, &zip, &staging, &app);
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_file(&zip);
    result.map(|()| app)
}

/// The .app bundle this binary runs from, if it can be replaced.
fn current_bundle() -> Result<PathBuf> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let app = exe
        .parent()
        .filter(|p| p.ends_with("Contents/MacOS"))
        .and_then(|p| p.parent()?.parent())
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or_else(|| {
            anyhow!(
                "Updates only work in the installed app. Download the new version from the release page instead."
            )
        })?;
    if app.to_string_lossy().contains("/AppTranslocation/") {
        bail!(
            "macOS runs Intesomnia from a temporary read-only copy. Move Intesomnia to Applications, open it from there and try again."
        );
    }
    let dir = app
        .parent()
        .ok_or_else(|| anyhow!("Intesomnia isn't in a folder"))?;
    let probe = dir.join(format!(".intesomnia-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|_| {
        anyhow!(
            "Intesomnia can't replace itself in {}. Download the new version from the release page instead.",
            dir.display()
        )
    })?;
    let _ = std::fs::remove_file(probe);
    Ok(app.to_path_buf())
}

fn download(url: &str, to: &Path, done: &AtomicU64) -> Result<()> {
    let _ = std::fs::remove_file(to);
    if let Some(path) = url.strip_prefix("file://").filter(|_| testing()) {
        std::fs::copy(path, to).with_context(|| format!("copy {path}"))?;
        done.store(std::fs::metadata(to)?.len(), Ordering::Relaxed);
        return Ok(());
    }
    crate::http::block_on(async {
        use std::io::Write as _;
        let mut response = client()?
            .get(url)
            .timeout(Duration::from_secs(900))
            .send()
            .await?
            .error_for_status()?;
        let mut file = std::fs::File::create(to)?;
        let mut total = 0u64;
        while let Some(chunk) = response.chunk().await? {
            file.write_all(&chunk)?;
            total += chunk.len() as u64;
            done.store(total, Ordering::Relaxed);
        }
        file.sync_all()?;
        anyhow::Ok(())
    })
    .map_err(|err| anyhow!("The download failed: {err:#}"))
}

fn unpack_and_swap(release: &Release, zip: &Path, staging: &Path, app: &Path) -> Result<()> {
    run(
        Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(zip)
            .arg(staging),
        "Couldn't unpack the update",
    )?;
    let new = std::fs::read_dir(staging)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or_else(|| anyhow!("The download has no app in it."))?;
    verify(&new, &release.version)?;
    let old = staging.join("previous.app");
    std::fs::rename(app, &old).context("Couldn't move the current app aside")?;
    if let Err(err) = std::fs::rename(&new, app) {
        let _ = std::fs::rename(&old, app);
        bail!("Couldn't put the new app in place: {err}");
    }
    Ok(())
}

/// The requirement every update must meet: an Apple-issued Developer ID
/// signature from our team, for our app.
fn requirement() -> String {
    format!(
        "=anchor apple generic and identifier \"{BUNDLE_ID}\" and certificate leaf[subject.OU] = \"{TEAM_ID}\""
    )
}

fn verify(app: &Path, version: &str) -> Result<()> {
    run(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict", "-R"])
            .arg(requirement())
            .arg(app),
        "The download isn't signed by Intesomnia's developer, so it wasn't installed",
    )?;
    let out = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", "Print :CFBundleShortVersionString"])
        .arg(app.join("Contents/Info.plist"))
        .output()?;
    let found = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // The bundle carries only the numeric part of versions like 1.2.0-beta.1.
    let expected = version.split(['-', '+']).next().unwrap_or(version);
    if found != expected {
        bail!("The download is version {found}, not {expected}, so it wasn't installed.");
    }
    Ok(())
}

fn run(command: &mut Command, what: &str) -> Result<()> {
    let out = command.output().with_context(|| what.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    // Tools start their messages with the file's path; the reason is enough.
    let err = String::from_utf8_lossy(&out.stderr);
    let first = err.lines().next().unwrap_or("").trim();
    let reason = first
        .split_once(": ")
        .filter(|(path, _)| path.starts_with('/'))
        .map_or(first, |(_, reason)| reason);
    bail!("{what} ({reason}).")
}

/// Open `app` once this process has exited, so the new copy starts with the
/// workspace saved and the MCP socket free.
pub fn relaunch(app: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt as _;
    let quote = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
    let mut open = String::from("/usr/bin/open -n");
    if let Some(dir) = std::env::var_os("INTESOMNIA_DATA_DIR") {
        open.push_str(&format!(
            " --env {}",
            quote(&format!("INTESOMNIA_DATA_DIR={}", dir.to_string_lossy()))
        ));
    }
    open.push(' ');
    open.push_str(&quote(&app.to_string_lossy()));
    let script = format!(
        "while kill -0 {} 2>/dev/null; do sleep 0.2; done; {open}",
        std::process::id()
    );
    Command::new("/bin/sh")
        .args(["-c", &script])
        // The new copy should not check or install again on a test's behalf.
        .env_remove("INTESOMNIA_TEST_UPDATE")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .context("Couldn't reopen Intesomnia")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(newer("0.4.0", "0.3.0"));
        assert!(newer("v0.10.0", "0.9.2"));
        assert!(newer("1.0.0", "0.99.99"));
        assert!(!newer("0.3.0", "0.3.0"));
        assert!(!newer("0.2.9", "0.3.0"));
    }

    #[test]
    fn reads_a_github_release() {
        let v = serde_json::json!({
            "tag_name": "v0.4.0",
            "html_url": "https://github.com/carlrosell/intesomnia/releases/tag/v0.4.0",
            "assets": [
                {"name": "Intesomnia-0.4.0-macos-arm64.zip.sha256", "browser_download_url": "https://x/sum", "size": 90},
                {"name": "Intesomnia-0.4.0-linux-x86_64.tar.gz", "browser_download_url": "https://x/linux-x86_64", "size": 4200000},
                {"name": "Intesomnia-0.4.0-macos-arm64.zip", "browser_download_url": "https://x/macos-arm64", "size": 4200000},
                {"name": "Intesomnia-0.4.0-linux-arm64.tar.gz", "browser_download_url": "https://x/linux-arm64", "size": 4200000}
            ]
        });
        let Some(suffix) = asset_suffix() else { return };
        let mine = suffix.trim_start_matches('-').split('.').next().unwrap();
        let release = parse_release(&v).unwrap();
        assert_eq!(release.version, "0.4.0");
        assert_eq!(release.asset_url, format!("https://x/{mine}"));
        assert_eq!(release.asset_size, 4200000);
        assert!(
            parse_release(&serde_json::json!({ "tag_name": "v0.4.0", "assets": [] })).is_none()
        );
    }

    #[test]
    fn requires_our_team_and_bundle() {
        let requirement = requirement();
        assert!(requirement.contains("identifier \"com.intesomnia.app\""));
        assert!(requirement.contains("leaf[subject.OU] = \"8JSX675783\""));
        // The packaging script signs with the identifier from Cargo.toml.
        assert!(include_str!("../Cargo.toml").contains(&format!("identifier = \"{BUNDLE_ID}\"")));
    }
}
