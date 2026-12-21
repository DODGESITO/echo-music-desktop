//! Downloads the installer, keeps it until Echo Music closes and installs it silently with a
//! hidden PowerShell helper (the same script and files as the Kotlin version's
//! `UpdateInstaller`, which fixed the 1.3.3/1.3.4 install failures).

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{Package, is_newer};

/// A silent install that did not work: that version is not retried automatically.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub version: String,
    pub code: i32,
    /// When it failed, in milliseconds since 1970 (0 if unknown).
    pub at: i64,
}

/// The updates folder (`%LOCALAPPDATA%\EchoMusic-updates`, shared with the Kotlin version).
pub struct Updates {
    dir: PathBuf,
}

/// Files kept between updates (what happened, for Ajustes and for diagnosing).
const KEPT: [&str; 3] = ["install.log", "history.log", "last-failure.json"];

impl Default for Updates {
    fn default() -> Self {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        Self::at(base.join("EchoMusic-updates"))
    }
}

impl Updates {
    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn folder(&self) -> &Path {
        &self.dir
    }

    fn pending_file(&self) -> PathBuf {
        self.dir.join("pending.json")
    }

    /// Written by the helper: msiexec's exit code (plain text, despite the name).
    fn outcome_file(&self) -> PathBuf {
        self.dir.join("result.json")
    }

    fn failure_file(&self) -> PathBuf {
        self.dir.join("last-failure.json")
    }

    fn read_json(path: &Path) -> Option<Value> {
        serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
    }

    /// Downloads `pkg` and checks it; returns the installer, ready to install at exit.
    pub fn download(
        &self,
        agent: &ureq::Agent,
        version: &str,
        pkg: &Package,
        progress: impl Fn(f32),
    ) -> Result<PathBuf, String> {
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let target = self.dir.join(format!("EchoMusic-{version}.msi"));
        let part = self.dir.join(format!("EchoMusic-{version}.msi.part"));
        let sha = match crate::local_path(&pkg.url) {
            Some(path) => {
                let bytes = fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
                fs::write(&part, &bytes).map_err(|e| e.to_string())?;
                progress(1.0);
                hex(&Sha256::digest(&bytes))
            }
            None => {
                let response = agent
                    .get(&pkg.url)
                    .header("Accept", "application/octet-stream")
                    .call()
                    .map_err(|e| e.to_string())?;
                let status = response.status().as_u16();
                if status != 200 {
                    return Err(format!("HTTP {status}"));
                }
                let total = if pkg.size > 0 {
                    pkg.size
                } else {
                    response
                        .headers()
                        .get("content-length")
                        .and_then(|v| v.to_str().ok()?.parse().ok())
                        .unwrap_or(0)
                };
                let mut reader = response
                    .into_body()
                    .into_with_config()
                    .limit(500 * 1024 * 1024)
                    .reader();
                let mut out = fs::File::create(&part).map_err(|e| e.to_string())?;
                let mut hasher = Sha256::new();
                let mut buf = vec![0u8; 64 * 1024];
                let mut read = 0u64;
                loop {
                    let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                    hasher.update(&buf[..n]);
                    read += n as u64;
                    if total > 0 {
                        progress((read as f32 / total as f32).min(1.0));
                    }
                }
                hex(&hasher.finalize())
            }
        };
        if !sha.eq_ignore_ascii_case(&pkg.sha256) {
            let _ = fs::remove_file(&part);
            return Err("el instalador descargado no coincide con su SHA-256".into());
        }
        let _ = fs::remove_file(&target);
        fs::rename(&part, &target).map_err(|e| e.to_string())?;
        let pending = json!({ "version": version, "file": target.to_string_lossy(), "sha256": sha, "attempts": 0 });
        fs::write(self.pending_file(), pending.to_string()).map_err(|e| e.to_string())?;
        Ok(target)
    }

    /// A verified installer newer than `current`, waiting to be installed. Never one that was
    /// already tried: a failed install is reported once instead of retried on every start.
    pub fn pending_installer(&self, current: &str) -> Option<PathBuf> {
        if self.outcome_file().exists() {
            return None;
        }
        let p = Self::read_json(&self.pending_file())?;
        let file = PathBuf::from(p["file"].as_str()?);
        let good = p["attempts"].as_u64().unwrap_or(0) == 0
            && is_newer(p["version"].as_str()?, current)
            && file_sha256(&file).is_some_and(|s| Some(s.as_str()) == p["sha256"].as_str());
        if !good {
            self.clear();
            return None;
        }
        Some(file)
    }

    pub fn pending_version(&self) -> Option<String> {
        Some(
            Self::read_json(&self.pending_file())?["version"]
                .as_str()?
                .to_string(),
        )
    }

    fn mark_attempt(&self) {
        if let Some(mut p) = Self::read_json(&self.pending_file()) {
            p["attempts"] = json!(p["attempts"].as_u64().unwrap_or(0) + 1);
            let _ = fs::write(self.pending_file(), p.to_string());
        }
    }

    /// The result of the last silent install (version, msiexec code), reported once.
    pub fn take_last_outcome(&self, current: &str) -> Option<(String, i32)> {
        let text = fs::read_to_string(self.outcome_file()).ok()?;
        let _ = fs::remove_file(self.outcome_file());
        let version = self
            .pending_version()
            .unwrap_or_else(|| current.to_string());
        self.clear();
        // Set-Content may write a byte order mark.
        let code = text
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .parse()
            .unwrap_or(-1);
        if code == 0 || code == 3010 {
            let _ = fs::remove_file(self.failure_file());
        } else {
            let at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            let failure = json!({ "version": version, "code": code, "at": at });
            let _ = fs::write(self.failure_file(), failure.to_string());
        }
        Some((version, code))
    }

    /// The last silent install that failed, if nothing newer was installed since.
    pub fn last_failure(&self, current: &str) -> Option<Failure> {
        let f = Self::read_json(&self.failure_file())?;
        let version = f["version"].as_str()?.to_string();
        if !is_newer(&version, current) {
            let _ = fs::remove_file(self.failure_file());
            return None;
        }
        Some(Failure {
            version,
            code: f["code"].as_i64().unwrap_or(-1) as i32,
            at: f["at"].as_i64().unwrap_or(0),
        })
    }

    pub fn clear(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !KEPT.iter().any(|k| name.eq_ignore_ascii_case(k)) && entry.path().is_file() {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    /// Only a copy installed for this user (in %LOCALAPPDATA%) can update without asking for
    /// administrator permission.
    pub fn can_auto_install(exe: &Path) -> bool {
        let Some(local) = std::env::var_os("LOCALAPPDATA") else {
            return false;
        };
        let exe = exe.to_string_lossy().to_lowercase();
        let local = local.to_string_lossy().to_lowercase();
        exe.starts_with(&local)
            && !Path::new(&exe)
                .components()
                .any(|c| c.as_os_str() == "target")
    }

    /// Starts a hidden helper that waits until this process has closed, installs `msi`
    /// silently and opens `exe` again. Call it right before exiting.
    pub fn install_after_exit(&self, msi: &Path, exe: &Path, reopen_minimized: bool) -> bool {
        if fs::create_dir_all(&self.dir).is_err() {
            return false;
        }
        let _ = fs::remove_file(self.outcome_file());
        self.mark_attempt();
        let script = self.dir.join("install-update.ps1");
        let text = self.script(msi, exe, &[std::process::id()], reopen_minimized);
        if fs::write(&script, text).is_err() {
            return false;
        }
        start_hidden(&script)
    }

    /// The helper: waits for `pids`, closes any other copy of `exe` (one hidden in the tray
    /// keeps the files in use), runs msiexec, writes its code and opens `exe` again.
    fn script(&self, msi: &Path, exe: &Path, pids: &[u32], reopen_minimized: bool) -> String {
        let path = |p: &Path| ps(&p.to_string_lossy());
        let name = exe
            .file_stem()
            .map_or("EchoMusic".into(), |s| s.to_string_lossy().into_owned());
        let pids = pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let msi_name = msi
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let reopen = if reopen_minimized {
            " -ArgumentList '--minimized'"
        } else {
            ""
        };
        let mut s = String::new();
        s += "$ErrorActionPreference = 'Continue'\n";
        s += &format!(
            "foreach ($id in @({pids})) {{ try {{ Wait-Process -Id $id -Timeout 120 -ErrorAction Stop }} catch {{}} }}\n"
        );
        s += &format!("$exe = {}\n", path(exe));
        s += &format!(
            "Get-Process -Name {} -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -eq $exe }} | Stop-Process -Force -ErrorAction SilentlyContinue\n",
            ps(&name)
        );
        s += "Start-Sleep -Seconds 2\n";
        s += &format!("$log = {}\n", path(&self.dir.join("install.log")));
        // 1618: another installation is running; wait for it and try again.
        s += "$code = 1618\n";
        s += "for ($i = 0; $i -lt 8 -and $code -eq 1618; $i++) {\n";
        s += "  if ($i -gt 0) { Start-Sleep -Seconds 15 }\n";
        // One string: Windows PowerShell 5.1 passes quotes inside an argument array
        // unreliably, and msiexec then fails at once with 1622 without installing.
        s += &format!(
            "  $p = Start-Process -FilePath 'msiexec.exe' -ArgumentList ('/i \"' + {} + '\" /qn /norestart /l*v \"' + $log + '\"') -Wait -PassThru\n",
            path(msi)
        );
        s += "  $code = $p.ExitCode\n}\n";
        s += &format!(
            "Set-Content -Path {} -Value $code\n",
            path(&self.outcome_file())
        );
        s += &format!(
            "Add-Content -Path {} -Value ((Get-Date -Format 's') + '  ' + {} + '  msiexec ' + $code)\n",
            path(&self.dir.join("history.log")),
            ps(&msi_name)
        );
        s += &format!("if (Test-Path $exe) {{ Start-Process -FilePath $exe{reopen} }}\n");
        s
    }
}

/// What a msiexec exit code means, in words.
pub fn describe(code: i32) -> String {
    match code {
        0 => "instalada".into(),
        3010 => "instalada, falta reiniciar Windows".into(),
        1602 => "se canceló".into(),
        1603 => "error grave del instalador".into(),
        1618 => "Windows estaba instalando otra cosa".into(),
        1619 => "no se encontró el instalador descargado".into(),
        1622 => "no se pudo abrir el registro de instalación".into(),
        1625 | 1643 => "una directiva de Windows no permite instalar".into(),
        1638 => "ya hay otra versión de Echo Music instalada de otra forma".into(),
        _ => format!("código {code}"),
    }
}

/// PowerShell single-quoted string.
fn ps(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn file_sha256(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).ok()?;
    Some(hex(&hasher.finalize()))
}

#[cfg(windows)]
fn start_hidden(script: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let command = |flags: u32| {
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(script)
            .creation_flags(flags)
            .spawn()
    };
    let flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
    // Out of any job this process is in, so it is not closed together with Echo Music.
    command(flags | CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| command(flags))
        .map_err(|e| log::warn!("update helper: {e}"))
        .is_ok()
}

#[cfg(not(windows))]
fn start_hidden(_script: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("echo-updater-test-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn pending_installer_is_checked_and_tried_once() {
        let dir = temp("pending");
        let updates = Updates::at(dir.clone());
        let msi = dir.join("EchoMusic-2.0.1.msi");
        fs::write(&msi, b"installer").unwrap();
        let sha = file_sha256(&msi).unwrap();
        let pending = json!({ "version": "2.0.1", "file": msi.to_string_lossy(), "sha256": sha });
        fs::write(dir.join("pending.json"), pending.to_string()).unwrap();
        assert_eq!(updates.pending_installer("2.0.0"), Some(msi.clone()));
        // Already installed (or older): forgotten.
        assert_eq!(updates.pending_installer("2.0.1"), None);
        assert!(!msi.exists());

        fs::write(&msi, b"installer").unwrap();
        fs::write(dir.join("pending.json"), pending.to_string()).unwrap();
        updates.mark_attempt();
        assert_eq!(updates.pending_installer("2.0.0"), None);
    }

    #[test]
    fn outcome_written_by_the_helper_is_reported_once() {
        let dir = temp("outcome");
        let updates = Updates::at(dir.clone());
        fs::write(
            dir.join("pending.json"),
            r#"{"version":"2.0.0","file":"x","sha256":"y"}"#,
        )
        .unwrap();
        fs::write(dir.join("result.json"), "\u{feff}1603\r\n").unwrap();
        assert_eq!(
            updates.take_last_outcome("1.3.6"),
            Some(("2.0.0".into(), 1603))
        );
        assert_eq!(updates.take_last_outcome("1.3.6"), None);
        assert_eq!(
            updates.last_failure("1.3.6").map(|f| (f.version, f.code)),
            Some(("2.0.0".into(), 1603))
        );
        // Installed by hand since then: nothing left to report.
        assert_eq!(updates.last_failure("2.0.0"), None);
    }

    #[test]
    fn script_quotes_paths_and_reopens() {
        let updates = Updates::at(PathBuf::from(
            r"C:\Users\O'Neil\AppData\Local\EchoMusic-updates",
        ));
        let s = updates.script(
            Path::new(r"C:\Users\O'Neil\AppData\Local\EchoMusic-updates\EchoMusic-2.0.0.msi"),
            Path::new(r"C:\Users\O'Neil\AppData\Local\EchoMusic\EchoMusic.exe"),
            &[42],
            true,
        );
        assert!(s.contains("Wait-Process -Id $id"));
        assert!(s.contains("@(42)"));
        assert!(s.contains(r"'C:\Users\O''Neil\AppData\Local\EchoMusic\EchoMusic.exe'"));
        assert!(s.contains("Get-Process -Name 'EchoMusic'"));
        assert!(s.contains("/qn /norestart"));
        assert!(s.contains("Start-Process -FilePath $exe -ArgumentList '--minimized'"));
    }
}
