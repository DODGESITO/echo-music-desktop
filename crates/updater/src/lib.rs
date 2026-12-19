//! Updates from the GitHub releases, like the Kotlin version (`UpdateChecker` and
//! `UpdateInstaller`): look for a newer release, download its .msi, check its SHA-256 and
//! install it silently once Echo Music has closed. It uses the same folder and files, so an
//! update started by the Kotlin version reports its result in this one.

mod install;
mod version;

use std::time::Duration;

use serde_json::Value;

pub use install::{Failure, Updates, describe};
pub use version::{compare, is_newer};

pub const REPO: &str = "DODGESITO/echo-music-desktop";
const USER_AGENT: &str = "EchoMusicDesktop";

/// The installer of a release, with the SHA-256 it must match before it is run.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// The release page.
    pub url: String,
    pub notes: String,
    /// None when the release has no .msi with a known checksum: then it installs only by hand.
    pub installer: Option<Package>,
}

/// An agent for GitHub: the installer download can take minutes on a slow connection.
pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .timeout_recv_body(Some(Duration::from_secs(15 * 60)))
        .http_status_as_error(false)
        .user_agent(USER_AGENT)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

/// Test hook: ECHO_MUSIC_UPDATE_FEED=<file> reads the releases (GitHub's JSON, one release or a
/// list) from that file instead of GitHub, and allows `file:///` installer links.
fn feed_override() -> Option<String> {
    std::env::var("ECHO_MUSIC_UPDATE_FEED")
        .ok()
        .filter(|v| !v.is_empty())
}

/// The newest release above `current`, or None when this is the latest. A pre-release copy
/// (a beta) also gets newer betas; a normal one only normal releases.
pub fn check(agent: &ureq::Agent, current: &str) -> Result<Option<Release>, String> {
    let wants_beta = version::is_prerelease(current);
    let releases = match feed_override() {
        Some(path) => {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
            serde_json::from_str::<Value>(&text).map_err(|e| e.to_string())?
        }
        None if wants_beta => get_json(
            agent,
            &format!("https://api.github.com/repos/{REPO}/releases?per_page=15"),
        )?,
        None => get_json(
            agent,
            &format!("https://api.github.com/repos/{REPO}/releases/latest"),
        )?,
    };
    let list = match releases {
        Value::Array(list) => list,
        one => vec![one],
    };
    let best = list
        .iter()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false))
        .filter(|r| wants_beta || !r["prerelease"].as_bool().unwrap_or(false))
        .filter_map(|r| Some((tag_version(r["tag_name"].as_str()?), r)))
        .filter(|(v, _)| is_newer(v, current))
        .max_by(|(a, _), (b, _)| compare(a, b));
    Ok(best.map(|(version, r)| Release {
        version,
        url: r["html_url"].as_str().unwrap_or_default().to_string(),
        notes: r["body"].as_str().unwrap_or_default().trim().to_string(),
        installer: installer_of(r, |url| get_text(agent, url)),
    }))
}

fn tag_version(tag: &str) -> String {
    let tag = tag.trim();
    tag.strip_prefix(['v', 'V']).unwrap_or(tag).to_string()
}

/// The .msi of a release and its checksum (GitHub's digest, or a "<name>.sha256" file).
fn installer_of(release: &Value, fetch_text: impl Fn(&str) -> Option<String>) -> Option<Package> {
    let assets = release["assets"].as_array()?;
    let name_of = |a: &Value| a["name"].as_str().unwrap_or_default().to_string();
    let msi = assets
        .iter()
        .find(|a| name_of(a).to_ascii_lowercase().ends_with(".msi"))?;
    let name = name_of(msi);
    let url = msi["browser_download_url"].as_str()?.to_string();
    let from_digest = msi["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(str::to_string);
    let sha = from_digest.or_else(|| {
        let sums = assets
            .iter()
            .find(|a| name_of(a).eq_ignore_ascii_case(&format!("{name}.sha256")))?;
        first_sha256(&fetch_text(sums["browser_download_url"].as_str()?)?)
    })?;
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(Package {
        name,
        url,
        size: msi["size"].as_u64().unwrap_or(0),
        sha256: sha.to_ascii_lowercase(),
    })
}

fn first_sha256(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_hexdigit())
        .find(|w| w.len() == 64)
        .map(str::to_string)
}

fn get_json(agent: &ureq::Agent, url: &str) -> Result<Value, String> {
    let mut response = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|_| "No se pudo conectar con GitHub.".to_string())?;
    match response.status().as_u16() {
        200 => {
            let text = response
                .body_mut()
                .read_to_string()
                .map_err(|e| e.to_string())?;
            serde_json::from_str(&text).map_err(|e| e.to_string())
        }
        404 => Err("Todavía no hay versiones publicadas.".into()),
        403 | 429 => Err("GitHub limitó las consultas; prueba más tarde.".into()),
        code => Err(format!("GitHub respondió {code}.")),
    }
}

fn get_text(agent: &ureq::Agent, url: &str) -> Option<String> {
    if let Some(path) = local_path(url) {
        return std::fs::read_to_string(path).ok();
    }
    let mut response = agent.get(url).call().ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    response.body_mut().read_to_string().ok()
}

/// A `file:///` link, only while testing with ECHO_MUSIC_UPDATE_FEED.
fn local_path(url: &str) -> Option<String> {
    feed_override()?;
    url.strip_prefix("file:///").map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn installer_uses_the_digest_or_the_sums_file() {
        let sha = "AB".repeat(32);
        let release = json!({ "assets": [
            { "name": "notes.txt", "browser_download_url": "x" },
            { "name": "EchoMusic-2.0.0.msi", "browser_download_url": "https://e/msi", "size": 7,
              "digest": format!("sha256:{sha}") }
        ]});
        let pkg = installer_of(&release, |_| None).unwrap();
        assert_eq!(pkg.sha256, sha.to_ascii_lowercase());
        assert_eq!((pkg.size, pkg.url.as_str()), (7, "https://e/msi"));

        let release = json!({ "assets": [
            { "name": "EchoMusic-2.0.0.msi", "browser_download_url": "https://e/msi" },
            { "name": "EchoMusic-2.0.0.msi.sha256", "browser_download_url": "https://e/sum" }
        ]});
        let sum = format!("{}  EchoMusic-2.0.0.msi\n", "c".repeat(64));
        let pkg = installer_of(&release, |url| {
            (url == "https://e/sum").then(|| sum.clone())
        });
        assert_eq!(pkg.unwrap().sha256, "c".repeat(64));
        // No checksum anywhere: it can only be installed by hand.
        assert!(installer_of(&release, |_| None).is_none());
    }
}
