//! Looking for a newer DiffCode on Windows and Linux, where nothing updates it: the latest release is checked at launch
//! and once a day while DiffCode stays open, and offered in the sidebar, a toast and a dialog whose Download fetches
//! the package. (The Mac app updates itself with Sparkle.)
//!
//! A copy that can install the update itself (`Platform::update_installer`) offers Update instead (#67): it downloads
//! the package, checks it against the release's SHA256SUMS, installs it (Linux) or has the installer ready (Windows),
//! and restarts — on Windows by closing and letting the installer open DiffCode again.
//!
//! The release is read from our own copy of it first (`MIRROR`, written by `release/publish_downloads_r2.sh`), whose
//! packages download from the same place: GitHub cannot be reached everywhere — where the connection to it fails, the
//! check said "the secure connection failed". GitHub's API answers when the copy cannot be read; Download then opens
//! the release page. Either way only a release that already carries the build for this system counts, so nobody is
//! sent to a page without it while the release is still being built.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::dialog::{DialogRequest, DialogStyle};
use super::{App, PlatformRequest};
use crate::core::lang::l;
use crate::core::lf;
use crate::icons::Icon;
use crate::platform::{HttpDownload, HttpGet, UpdateInstall};

pub const LATEST: &str = "https://api.github.com/repos/ihou/DiffCode/releases/latest";
/// Our copy of the latest release: its version, page, packages and what is new.
pub const MIRROR: &str = "https://r2-public.nanshanbei.com/diffcode/releases/latest.json";
const RELEASE_PAGE: &str = "https://github.com/ihou/DiffCode/releases/tag/";
/// What a release must carry to be offered here: the Windows installer, or the Linux package for this processor.
fn package() -> String {
    if cfg!(target_os = "linux") {
        format!("DiffCode-linux-{}.tar.gz", std::env::consts::ARCH)
    } else {
        "DiffCode-Setup-x64.exe".into()
    }
}
/// The release's checksums of the packages for this system, beside them.
fn checksums() -> &'static str {
    if cfg!(target_os = "linux") {
        "SHA256SUMS-linux.txt"
    } else {
        "SHA256SUMS-windows.txt"
    }
}
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// The version running.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// The version newer releases are measured against: the one running, or DIFFCODE_TEST_VERSION's, to try an update
/// with a build that is not older than the release.
fn running() -> String {
    std::env::var("DIFFCODE_TEST_VERSION").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| CURRENT.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Without the tag's leading "v".
    pub version: String,
    pub page: String,
    /// The package for this system, from our copy; None: Download opens `page`.
    pub download: Option<String>,
    /// What is new, a few words for each change, in the interface's language.
    pub notes: Vec<String>,
    /// The package's size in bytes, from our copy: how far a download has got before the server says.
    pub size: Option<u64>,
}

impl Install {
    /// How far the download has got, from 0 to 1, when the whole size is known.
    pub fn fraction(&self) -> Option<f32> {
        match self {
            Install::Downloading { done, total: Some(total), .. } if *total > 0 => Some((*done as f32 / *total as f32).min(1.0)),
            _ => None,
        }
    }

    /// The download's progress in a few characters: "45%", else the bytes so far.
    pub fn progress_text(&self) -> String {
        match (self, self.fraction()) {
            (_, Some(f)) => format!("{}%", (f * 100.0).floor() as u32),
            (Install::Downloading { done, .. }, None) => crate::core::util::byte_size_string(*done),
            _ => String::new(),
        }
    }
}

/// An update on its way in (#67).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    /// Fetching the package: the bytes so far, of the whole when known.
    Downloading { version: String, done: u64, total: Option<u64> },
    /// Downloaded and checked, and on Linux installed: a restart finishes it. `installer`: what installs it once
    /// DiffCode has closed (Windows).
    Ready { version: String, installer: Option<(PathBuf, Vec<String>)> },
}

#[derive(Default)]
pub struct Updates {
    http: Option<HttpGet>,
    /// A release newer than this one, from the last check.
    pub available: Option<Release>,
    pub checking: bool,
    /// How the last check ended: Ok, or why it could not be done.
    pub last: Option<Result<(), String>>,
    /// The check under way was asked for (Settings, Find Action), so it answers even when there is nothing new.
    manual: bool,
    next: Option<Instant>,
    download: Option<HttpDownload>,
    installer: Option<UpdateInstall>,
    /// An update being downloaded or ready to finish.
    pub install: Option<Install>,
    /// Restarting to finish the update: the installer to run once DiffCode has closed.
    pub restart_into: Option<(PathBuf, Vec<String>)>,
}

/// What runs once DiffCode has closed: the installer of an update, which must not find DiffCode still running.
static AFTER_EXIT: Mutex<Option<(PathBuf, Vec<String>)>> = Mutex::new(None);

/// Leaves `program` to run once DiffCode has closed (`run_after_exit`).
pub fn run_once_closed(program: PathBuf, arguments: Vec<String>) {
    if let Ok(mut after) = AFTER_EXIT.lock() {
        *after = Some((program, arguments));
    }
}

/// Runs the installer an update left to run once DiffCode has closed (#67). The shell calls it last, after the
/// window has gone and its locks are let go.
pub fn run_after_exit() {
    let Some((program, arguments)) = AFTER_EXIT.lock().ok().and_then(|mut a| a.take()) else { return };
    let _ = std::process::Command::new(program).args(arguments).spawn();
}

/// The program to start again on a restart. On Linux an update replaced the file the running copy came from, which
/// the system then names "… (deleted)": the new one is at the name without it.
pub fn own_program() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let text = exe.to_string_lossy();
    Some(match text.strip_suffix(" (deleted)") {
        Some(name) => PathBuf::from(name),
        None => exe,
    })
}

/// The checksum `sums` (lines of `sha256sum`'s "hash  name", or "hash *name") gives `name`.
fn checksum_in(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    })
}

/// The latest release from GitHub's JSON for it: None when it does not carry the build for this system yet.
pub fn parse_release(json: &str) -> Result<Option<Release>, String> {
    parse_release_for(json, &package())
}

fn parse_release_for(json: &str, package: &str) -> Result<Option<Release>, String> {
    let tag = string_field(json, "tag_name").ok_or_else(|| l("GitHub sent an unexpected reply", "GitHub 返回了意外的内容"))?;
    if !json.contains(&format!("\"{package}\"")) {
        return Ok(None);
    }
    Ok(Some(Release { version: tag.trim_start_matches('v').to_string(), page: format!("{RELEASE_PAGE}{tag}"), download: None, notes: Vec::new(), size: None }))
}

/// The latest release from our copy's `latest.json`: None when it does not carry the build for this system yet.
pub fn parse_mirror(json: &str) -> Result<Option<Release>, String> {
    parse_mirror_for(json, &package(), crate::core::lang::is_chinese())
}

fn parse_mirror_for(json: &str, package: &str, chinese: bool) -> Result<Option<Release>, String> {
    let version = string_field(json, "version").ok_or_else(|| l("the update server sent an unexpected reply", "更新服务器返回了意外的内容"))?;
    let Some(download) = string_field(json, package) else { return Ok(None) };
    let page = string_field(json, "page").unwrap_or_else(|| format!("{RELEASE_PAGE}v{version}"));
    let notes = string_list(json, if chinese { "notes_zh" } else { "notes_en" });
    let size = number_in(json, "sizes", package);
    Ok(Some(Release { version, page, download: Some(download), notes, size }))
}

/// A number in the object `object` of `json`, under `name`.
fn number_in(json: &str, object: &str, name: &str) -> Option<u64> {
    let rest = &json[json.find(&format!("\"{object}\""))?..];
    let rest = &rest[..rest.find('}')?];
    let rest = &rest[rest.find(&format!("\"{name}\""))? + name.len() + 2..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok()
}

/// Where the latest release is read: our copy, and GitHub when the copy cannot be read. The copy's error is the one
/// told when neither answers.
fn latest_release(http: &HttpGet) -> Result<Option<Release>, String> {
    // DIFFCODE_UPDATE_URL: another latest.json, to try an update from a server of one's own.
    let mirror = std::env::var("DIFFCODE_UPDATE_URL").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| MIRROR.to_string());
    match http(&mirror).and_then(|json| parse_mirror(&json)) {
        Ok(release) => Ok(release),
        Err(e) => http(LATEST).and_then(|json| parse_release(&json)).map_err(|_| e),
    }
}

/// The strings of the first `"name": ["…", "…"]` in `json` (no escapes are expected).
fn string_list(json: &str, name: &str) -> Vec<String> {
    let Some(at) = json.find(&format!("\"{name}\"")) else { return Vec::new() };
    let rest = json[at + name.len() + 2..].trim_start();
    let Some(rest) = rest.strip_prefix(':').map(str::trim_start).and_then(|r| r.strip_prefix('[')) else { return Vec::new() };
    let Some(end) = rest.find(']') else { return Vec::new() };
    rest[..end].split('"').skip(1).step_by(2).map(str::to_string).filter(|s| !s.is_empty()).collect()
}

/// The value of the first `"name": "value"` in `json` (no escapes are expected in the fields read).
fn string_field(json: &str, name: &str) -> Option<String> {
    let rest = &json[json.find(&format!("\"{name}\""))? + name.len() + 2..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

/// Whether version `a` comes after `b`, comparing the numbers of "major.minor.patch" (a suffix such as "-beta" is
/// ignored).
pub fn is_newer(a: &str, b: &str) -> bool {
    let numbers = |v: &str| -> Vec<u64> {
        let core = v.split(['-', '+']).next().unwrap_or("");
        core.split('.').map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)).collect()
    };
    let (mut x, mut y) = (numbers(a), numbers(b));
    let n = x.len().max(y.len());
    x.resize(n, 0);
    y.resize(n, 0);
    x > y
}

impl App {
    /// Where the platform can fetch from the web: Windows, and Linux with curl or wget. The harness never checks.
    pub fn updates_supported(&self) -> bool {
        self.update.http.is_some()
    }

    pub(super) fn start_updates(&mut self, http: Option<HttpGet>, download: Option<HttpDownload>, installer: Option<UpdateInstall>) {
        self.update.http = http;
        self.update.download = download;
        self.update.installer = installer;
        if self.looks_for_updates() {
            self.check_for_updates(false);
        }
    }

    /// Whether this window looks for updates by itself. A folder's own window does not, as one per folder would ask as
    /// often as there are windows; it shows the version and looks when asked to (#193).
    fn looks_for_updates(&self) -> bool {
        self.settings.check_updates && self.single.is_none()
    }

    /// The daily check while DiffCode stays open; run every frame, cheap until it is due.
    pub(super) fn tick_updates(&mut self) {
        if self.looks_for_updates() && self.update.next.is_some_and(|t| Instant::now() >= t) {
            self.check_for_updates(false);
        }
    }

    /// Looks for a newer release. `manual`: asked for, so the answer shows whatever it is.
    pub fn check_for_updates(&mut self, manual: bool) {
        let Some(http) = self.update.http.clone() else {
            if manual {
                self.show_toast(l("This copy of DiffCode does not check for updates", "这个 DiffCode 不检查更新"));
            }
            return;
        };
        self.update.manual |= manual;
        if self.update.checking {
            return;
        }
        self.update.checking = true;
        self.update.next = None;
        self.jobs.spawn(move || latest_release(&http), |app, result| app.finished_update_check(result));
    }

    fn finished_update_check(&mut self, result: Result<Option<Release>, String>) {
        self.update.checking = false;
        self.update.next = Some(Instant::now() + DAY);
        let manual = std::mem::take(&mut self.update.manual);
        match result {
            Ok(Some(release)) if is_newer(&release.version, &running()) => {
                let news = self.update.available.as_ref() != Some(&release);
                // A release newer than the update ready to finish is offered in its place.
                if matches!(&self.update.install, Some(Install::Ready { version, .. }) if *version != release.version) {
                    self.update.install = None;
                }
                let skipped = self.settings.skipped_update.as_deref() == Some(release.version.as_str());
                self.update.available = Some(release.clone());
                self.update.last = Some(Ok(()));
                if manual {
                    self.show_update_dialog();
                } else if news && !skipped {
                    let v = release.version;
                    self.show_toast_action(lf!("DiffCode {v} is available", "DiffCode {v} 已发布"), l("Details", "查看"), |app| app.show_update_dialog());
                }
            }
            Ok(_) => {
                self.update.available = None;
                self.update.last = Some(Ok(()));
                if manual {
                    self.show_toast(lf!("DiffCode {CURRENT} is up to date", "DiffCode {CURRENT} 已是最新版本"));
                }
            }
            Err(e) => {
                if manual {
                    self.show_toast(lf!("Couldn't check for updates: {e}", "检查更新失败：{e}"));
                }
                self.update.last = Some(Err(e));
            }
        }
    }

    /// The newer release, unless it is the one the user chose to skip.
    pub fn update_offered(&self) -> Option<&Release> {
        self.update.available.as_ref().filter(|r| self.settings.skipped_update.as_deref() != Some(r.version.as_str()))
    }

    /// Download (the package, or the release page), Later, or Skip This Version.
    /// Whether this copy can download and install `release` itself (#67).
    pub fn can_install(&self, release: &Release) -> bool {
        release.download.is_some() && self.update.download.is_some() && self.update.installer.is_some()
    }

    pub fn show_update_dialog(&mut self) {
        match &self.update.install {
            Some(Install::Ready { .. }) => return self.show_ready_dialog(),
            Some(Install::Downloading { .. }) => return,
            None => {}
        }
        let Some(release) = self.update.available.clone() else { return };
        let v = release.version.clone();
        let mut message = String::new();
        if !release.notes.is_empty() {
            let news = release.notes.join(&l("; ", "；"));
            message = lf!("What's new: {news}.\n\n", "新版本：{news}。\n\n");
        }
        if self.can_install(&release) {
            message += &if cfg!(target_os = "linux") {
                lf!(
                    "You have {CURRENT}. Update downloads and installs it; it is used once DiffCode restarts. Your projects and settings are kept.",
                    "当前版本是 {CURRENT}。点「更新」下载并安装新版本，重启 DiffCode 后生效，项目和设置会保留。"
                )
            } else {
                lf!(
                    "You have {CURRENT}. Update downloads it; DiffCode then closes, installs it and opens again. Your projects and settings are kept.",
                    "当前版本是 {CURRENT}。点「更新」下载新版本，之后 DiffCode 会关闭、安装并重新打开，项目和设置会保留。"
                )
            };
            let mut request = DialogRequest::new(DialogStyle::Info, Icon::ArrowDownload, lf!("DiffCode {v} is available", "DiffCode {v} 已发布"), l("Update", "更新"))
                .message(message)
                .confirm(move |app| app.start_update(release));
            request.cancel_title = Some(l("Later", "稍后"));
            request.alternate_title = Some(l("Skip This Version", "跳过此版本"));
            request.on_alternate = Some(Box::new(move |app: &mut App| {
                app.settings.skipped_update = Some(v);
                app.settings.save();
            }));
            self.ask(request);
            return;
        }
        message += &match (release.download.is_some(), cfg!(target_os = "linux")) {
            (true, true) => lf!(
                "You have {CURRENT}. Download saves the Linux package; run install.sh from it to update. Your projects and settings are kept.",
                "当前版本是 {CURRENT}。点「下载」保存 Linux 安装包，运行其中的 install.sh 即可更新，项目和设置会保留。"
            ),
            (true, false) => lf!(
                "You have {CURRENT}. Download saves the installer; installing it keeps your projects and settings.",
                "当前版本是 {CURRENT}。点「下载」保存安装包，安装新版本会保留你的项目和设置。"
            ),
            (false, true) => lf!(
                "You have {CURRENT}. The download page has the Linux package and what is new; run install.sh from the new download to update. Your projects and settings are kept.",
                "当前版本是 {CURRENT}。下载页上有 Linux 安装包和更新说明；运行新下载包里的 install.sh 即可更新，项目和设置会保留。"
            ),
            (false, false) => lf!(
                "You have {CURRENT}. The download page has the installer and what is new; installing it keeps your projects and settings.",
                "当前版本是 {CURRENT}。下载页上有安装包和更新说明；安装新版本会保留你的项目和设置。"
            ),
        };
        let target = release.download.clone().unwrap_or(release.page.clone());
        let mut request = DialogRequest::new(DialogStyle::Info, Icon::ArrowDownload, lf!("DiffCode {v} is available", "DiffCode {v} 已发布"), l("Download", "下载"))
            .message(message)
            .confirm(move |app| app.requests.push(PlatformRequest::OpenUrl(target)));
        request.cancel_title = Some(l("Later", "稍后"));
        request.alternate_title = Some(l("Skip This Version", "跳过此版本"));
        request.on_alternate = Some(Box::new(move |app: &mut App| {
            app.settings.skipped_update = Some(v);
            app.settings.save();
        }));
        self.ask(request);
    }
    /// Downloads `release`'s package, checks it and installs it (Linux) or readies its installer (Windows), then asks
    /// to restart (#67).
    pub fn start_update(&mut self, release: Release) {
        let (Some(http), Some(download), Some(install), Some(url)) =
            (self.update.http.clone(), self.update.download.clone(), self.update.installer.clone(), release.download.clone())
        else {
            return;
        };
        if self.update.install.is_some() {
            return;
        }
        let version = release.version.clone();
        self.update.install = Some(Install::Downloading { version: version.clone(), done: 0, total: release.size });
        let poster = self.jobs.poster();
        let (v, size) = (version.clone(), release.size);
        let work = move || {
            // Told to the interface about every tenth of a second, and at the end.
            let shown = std::cell::Cell::new(None::<Instant>);
            let progress = move |done: u64, total: Option<u64>| {
                let total = total.or(size);
                let end = total == Some(done);
                if !end && shown.get().is_some_and(|t| t.elapsed() < Duration::from_millis(100)) {
                    return;
                }
                shown.set(Some(Instant::now()));
                let v = v.clone();
                poster.post(move |app: &mut App| {
                    if let Some(Install::Downloading { version, done: d, total: t }) = &mut app.update.install {
                        if *version == v {
                            (*d, *t) = (done, total.or(*t));
                        }
                    }
                });
            };
            fetch_update(&http, &download, &install, &url, &v_dir(&release.version), &progress)
        };
        self.jobs.spawn(work, move |app, result| app.finished_update_download(version, result));
    }

    fn finished_update_download(&mut self, version: String, result: Result<Option<(PathBuf, Vec<String>)>, String>) {
        match result {
            Ok(installer) => {
                self.update.install = Some(Install::Ready { version, installer });
                self.show_ready_dialog();
            }
            Err(e) => {
                self.update.install = None;
                let target = self.update.available.as_ref().map(|r| r.download.clone().unwrap_or(r.page.clone()));
                let mut request = DialogRequest::new(DialogStyle::Caution, Icon::Warning, lf!("Couldn't update to DiffCode {version}", "无法更新到 DiffCode {version}"), l("Download", "下载"))
                    .message(lf!("{e}.\n\nDownload saves the package, to install it yourself.", "{e}。\n\n点「下载」保存安装包，可以自己安装。"));
                if let Some(target) = target {
                    request = request.confirm(move |app| app.requests.push(PlatformRequest::OpenUrl(target)));
                }
                request.cancel_title = Some(l("Close", "关闭"));
                self.ask(request);
            }
        }
    }

    /// Asks to restart into the update downloaded.
    pub fn show_ready_dialog(&mut self) {
        let Some(Install::Ready { version: v, installer }) = self.update.install.clone() else { return };
        let (title, message, confirm) = if installer.is_some() {
            (
                lf!("DiffCode {v} is ready to install", "DiffCode {v} 已下载"),
                l("DiffCode closes, installs it and opens again. Your projects and settings are kept.", "DiffCode 会关闭、安装新版本并重新打开，项目和设置会保留。"),
                l("Restart and Install", "重启并安装"),
            )
        } else {
            (lf!("DiffCode {v} is installed", "DiffCode {v} 已安装"), l("Restart DiffCode to use it.", "重启 DiffCode 即可使用新版本。"), l("Restart Now", "立即重启"))
        };
        let mut request = DialogRequest::new(DialogStyle::Info, Icon::ArrowDownload, title, confirm).message(message).confirm(|app| app.restart_to_update());
        request.cancel_title = Some(l("Later", "稍后"));
        self.ask(request);
    }

    /// Restarts into the update downloaded: on Windows, its installer runs once DiffCode has closed.
    pub fn restart_to_update(&mut self) {
        if let Some(Install::Ready { installer, .. }) = &self.update.install {
            self.update.restart_into = installer.clone();
            self.restart_now();
        }
    }
}

/// Where a version's package is downloaded to: a folder of its own in the system's temporary folder, the other
/// versions' cleared away.
fn v_dir(version: &str) -> PathBuf {
    let base = std::env::temp_dir().join("DiffCode-update");
    if let Ok(entries) = std::fs::read_dir(&base) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy() != version {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    base.join(version)
}

/// Downloads the package at `url` into `dir` (unless it is there already), checks it against the release's
/// checksums and installs it.
fn fetch_update(
    http: &HttpGet,
    download: &HttpDownload,
    install: &UpdateInstall,
    url: &str,
    dir: &Path,
    progress: &dyn Fn(u64, Option<u64>),
) -> Result<Option<(PathBuf, Vec<String>)>, String> {
    let name = package();
    let sums_url = format!("{}/{}", url.rsplit_once('/').map_or(url, |(base, _)| base), checksums());
    let sums = http(&sums_url).map_err(|e| lf!("couldn't read the release's checksums: {e}", "无法读取发布的校验和：{e}"))?;
    let expected = checksum_in(&sums, &name).ok_or_else(|| l("the release has no checksum for this package", "发布中没有这个安装包的校验和"))?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(&name);
    let matches = |p: &Path| crate::core::util::sha256_file(p).is_ok_and(|h| h == expected);
    if !matches(&path) {
        let part = dir.join(format!("{name}.part"));
        let _ = std::fs::remove_file(&part);
        download(url, &part, progress).map_err(|e| lf!("couldn't download it: {e}", "下载失败：{e}"))?;
        if !matches(&part) {
            let _ = std::fs::remove_file(&part);
            return Err(l("the download is damaged: its checksum does not match the release's", "下载的文件已损坏：校验和与发布的不符"));
        }
        std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
    }
    install(&path).map_err(|e| lf!("couldn't install it: {e}", "安装失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.3.1", "0.3.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.99.99"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.3.0", "0.3.1"));
        assert!(!is_newer("0.3.1-beta", "0.3.1"));
    }

    #[test]
    fn reads_the_release() {
        let json = r#"{"url":"x","html_url":"https://github.com/ihou/DiffCode/releases/tag/v0.3.1","tag_name" : "v0.3.1",
            "author":{"html_url":"https://github.com/someone"},
            "assets":[{"name":"DiffCode.pkg"},{"name": "DiffCode-Setup-x64.exe","browser_download_url":"u"}]}"#;
        let r = parse_release_for(json, "DiffCode-Setup-x64.exe").unwrap().unwrap();
        assert_eq!(r.version, "0.3.1");
        assert_eq!(r.page, "https://github.com/ihou/DiffCode/releases/tag/v0.3.1");
        // Published, but the Windows build is not attached yet.
        assert_eq!(parse_release_for(r#"{"tag_name":"v0.3.2","assets":[{"name":"DiffCode.pkg"}]}"#, "DiffCode-Setup-x64.exe"), Ok(None));
        assert!(parse_release(r#"{"message":"API rate limit exceeded"}"#).is_err());
    }

    #[test]
    fn linux_waits_for_its_own_package() {
        // The Windows installer is up, the Linux packages are still being built.
        let windows_only = r#"{"tag_name":"v0.5.0","assets":[{"name":"DiffCode-Setup-x64.exe"}]}"#;
        assert_eq!(parse_release_for(windows_only, "DiffCode-linux-x86_64.tar.gz"), Ok(None));
        let both = r#"{"tag_name":"v0.5.0","assets":[{"name":"DiffCode-Setup-x64.exe"},{"name":"DiffCode-linux-x86_64.tar.gz"}]}"#;
        assert_eq!(parse_release_for(both, "DiffCode-linux-x86_64.tar.gz").unwrap().map(|r| r.version), Some("0.5.0".into()));
        // An Arm machine wants the Arm package.
        assert_eq!(parse_release_for(both, "DiffCode-linux-aarch64.tar.gz"), Ok(None));
        assert!(package().starts_with("DiffCode-"));
    }

    /// What `release/publish_downloads_r2.sh` writes.
    const MIRRORED: &str = r#"{
  "version": "0.18.0",
  "page": "https://github.com/ihou/DiffCode/releases/tag/v0.18.0",
  "files": {
    "DiffCode-Setup-x64.exe": "https://r2-public.nanshanbei.com/diffcode/releases/0.18.0/DiffCode-Setup-x64.exe",
    "DiffCode-linux-x86_64.tar.gz": "https://r2-public.nanshanbei.com/diffcode/releases/0.18.0/DiffCode-linux-x86_64.tar.gz"
  },
  "notes_en": ["Prominent scroll bars", "Update checks without GitHub"],
  "notes_zh": ["醒目的滚动条", "检查更新不再依赖 GitHub"]
}"#;

    #[test]
    fn reads_our_copy_of_the_release() {
        let r = parse_mirror_for(MIRRORED, "DiffCode-Setup-x64.exe", false).unwrap().unwrap();
        assert_eq!(r.version, "0.18.0");
        assert_eq!(r.page, "https://github.com/ihou/DiffCode/releases/tag/v0.18.0");
        assert_eq!(r.download.as_deref(), Some("https://r2-public.nanshanbei.com/diffcode/releases/0.18.0/DiffCode-Setup-x64.exe"));
        assert_eq!(r.notes, vec!["Prominent scroll bars", "Update checks without GitHub"]);
        let zh = parse_mirror_for(MIRRORED, "DiffCode-linux-x86_64.tar.gz", true).unwrap().unwrap();
        assert_eq!(zh.download.as_deref(), Some("https://r2-public.nanshanbei.com/diffcode/releases/0.18.0/DiffCode-linux-x86_64.tar.gz"));
        assert_eq!(zh.notes, vec!["醒目的滚动条", "检查更新不再依赖 GitHub"]);
        // Not carrying this system's package (yet): nothing to offer.
        assert_eq!(parse_mirror_for(MIRRORED, "DiffCode-linux-aarch64.tar.gz", false), Ok(None));
        // Something else answered (a captive portal's page, an error).
        assert!(parse_mirror_for("<html>Sign in</html>", "DiffCode-Setup-x64.exe", false).is_err());
        // No notes: none shown.
        let bare = r#"{"version":"0.18.1","files":{"DiffCode-Setup-x64.exe":"u"}}"#;
        let r = parse_mirror_for(bare, "DiffCode-Setup-x64.exe", false).unwrap().unwrap();
        assert_eq!((r.page.as_str(), r.notes.len()), ("https://github.com/ihou/DiffCode/releases/tag/v0.18.1", 0));
    }

    #[test]
    fn github_answers_when_our_copy_cannot_be_read() {
        let github = r#"{"tag_name":"v0.18.0","assets":[{"name":"DiffCode-Setup-x64.exe"},{"name":"DiffCode-linux-x86_64.tar.gz"},{"name":"DiffCode-linux-aarch64.tar.gz"}]}"#;
        let fake = |mirror: Result<&'static str, &'static str>, hub: Result<&'static str, &'static str>| -> HttpGet {
            std::sync::Arc::new(move |url: &str| {
                let answer = if url == MIRROR { mirror } else { hub };
                answer.map(str::to_string).map_err(str::to_string)
            })
        };
        // Our copy answers: GitHub is not asked, and Download fetches the package from the copy.
        let r = latest_release(&fake(Ok(MIRRORED), Err("not asked"))).unwrap();
        if package() != "DiffCode-linux-aarch64.tar.gz" {
            assert!(r.unwrap().download.is_some());
        }
        // Our copy is out of reach: GitHub's release, whose Download opens the page.
        let r = latest_release(&fake(Err("could not connect to the server"), Ok(github))).unwrap().unwrap();
        assert_eq!((r.version.as_str(), r.download), ("0.18.0", None));
        // Neither: what our copy said.
        assert_eq!(latest_release(&fake(Err("could not connect to the server"), Err("the secure connection failed"))), Err("could not connect to the server".into()));
    }
    /// A folder's own window shows the version too, and looks for a newer one when asked, not by itself (#193).
    #[test]
    fn a_folder_window_looks_for_updates_only_when_asked() {
        use crate::app::launch::SingleRepository;
        use crate::app::settings::Settings;
        let dir = tempfile::tempdir().unwrap();
        for single in [false, true] {
            let mut app = App::new(Settings::load(&dir.path().join("settings.ini")));
            app.settings.check_updates = true;
            if single {
                app.open_single(SingleRepository { folder: dir.path().to_path_buf(), roots: Vec::new(), in_repository: false });
            }
            app.start_updates(Some(std::sync::Arc::new(|_: &str| Err("not here".to_string()))), None, None);
            assert!(app.updates_supported(), "the version has its row in Settings");
            assert_eq!(app.update.checking, !single);
            app.update.checking = false;
            app.update.next = Some(Instant::now());
            app.tick_updates();
            assert_eq!(app.update.checking, !single, "a day later");
            app.update.checking = false;
            app.check_for_updates(true);
            assert!(app.update.checking);
        }
    }

    #[test]
    fn reads_the_package_size_when_our_copy_has_it() {
        let json = r#"{"version":"0.24.0","files":{"DiffCode-Setup-x64.exe":"u","DiffCode-windows-x64.zip":"z"},
            "sizes":{"DiffCode-Setup-x64.exe": 4123456, "DiffCode-windows-x64.zip": 5}}"#;
        assert_eq!(parse_mirror_for(json, "DiffCode-Setup-x64.exe", false).unwrap().unwrap().size, Some(4123456));
        assert_eq!(parse_mirror_for(MIRRORED, "DiffCode-Setup-x64.exe", false).unwrap().unwrap().size, None);
    }

    #[test]
    fn finds_the_package_in_the_checksums() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let sums = format!("{a}  DiffCode-Setup-x64.exe\n{b} *DiffCode-windows-x64.zip\n");
        assert_eq!(checksum_in(&sums, "DiffCode-Setup-x64.exe"), Some(a));
        assert_eq!(checksum_in(&sums, "DiffCode-windows-x64.zip"), Some("b".repeat(64)));
        assert_eq!(checksum_in(&sums, "DiffCode-linux-x86_64.tar.gz"), None);
        assert_eq!(checksum_in("nothing  DiffCode-Setup-x64.exe", "DiffCode-Setup-x64.exe"), None);
    }

    #[test]
    fn an_update_is_installed_only_when_its_checksum_matches() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let name = package();
        let good = b"the new DiffCode".to_vec();
        let reference = dir.path().join("reference");
        std::fs::write(&reference, &good).unwrap();
        let hash = crate::core::util::sha256_file(&reference).unwrap();
        let sums: HttpGet = {
            let line = format!("{hash}  {name}\n");
            Arc::new(move |url: &str| if url == "https://example.com/1.0/".to_string() + checksums() { Ok(line.clone()) } else { Err(format!("unexpected {url}")) })
        };
        let downloads = Arc::new(AtomicUsize::new(0));
        let serve = |body: Vec<u8>, downloads: Arc<AtomicUsize>| -> HttpDownload {
            Arc::new(move |_: &str, path: &Path, progress: &dyn Fn(u64, Option<u64>)| {
                downloads.fetch_add(1, Ordering::SeqCst);
                progress(body.len() as u64, Some(body.len() as u64));
                std::fs::write(path, &body).map_err(|e| e.to_string())
            })
        };
        let installed: UpdateInstall = Arc::new(|p: &Path| Ok(Some((p.to_path_buf(), vec!["/SILENT".to_string()]))));
        let url = format!("https://example.com/1.0/{name}");
        let target = dir.path().join("1.0");
        // Damaged on the way: not installed, and nothing kept.
        let e = fetch_update(&sums, &serve(b"garbage".to_vec(), downloads.clone()), &installed, &url, &target, &|_, _| {}).unwrap_err();
        assert!(e.contains("checksum"), "{e}");
        assert!(!target.join(&name).exists() && !target.join(format!("{name}.part")).exists());
        // Whole: installed from where it was saved.
        let r = fetch_update(&sums, &serve(good.clone(), downloads.clone()), &installed, &url, &target, &|_, _| {}).unwrap();
        assert_eq!(r, Some((target.join(&name), vec!["/SILENT".to_string()])));
        // Asked again (Later, then Update): the file already there is used, not downloaded again.
        let before = downloads.load(Ordering::SeqCst);
        fetch_update(&sums, &serve(good, downloads.clone()), &installed, &url, &target, &|_, _| {}).unwrap();
        assert_eq!(downloads.load(Ordering::SeqCst), before);
        // No checksums to check it against: not downloaded at all.
        let none: HttpGet = Arc::new(|_: &str| Err("could not connect to the server".to_string()));
        let e = fetch_update(&none, &serve(Vec::new(), downloads.clone()), &installed, &url, &dir.path().join("2.0"), &|_, _| {}).unwrap_err();
        assert!(e.contains("could not connect"), "{e}");
    }

    #[test]
    fn a_restart_after_a_linux_update_starts_the_new_program() {
        assert!(own_program().is_some_and(|p| !p.to_string_lossy().ends_with(" (deleted)")));
    }
}
