//! A project's own icon, for the project list in place of its monogram: the icon its IDE was given, its app's icon
//! (Android, iOS and macOS, Flutter, React Native, Electron, Tauri, .NET, Godot, a browser or editor extension…), its
//! site's favicon, or failing those a logo. Looked for only where each kind of project keeps it, never by walking the
//! repository; the Mac app looks in the same places (`ProjectIcon.swift`).

use crate::theme_file::Json;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Where to look, by tier (a lower tier wins outright; within one, the size that suits the list best). Paths are from
/// the repository's root: `*` stands for any part of one name, `{a,b}` for either, `$name` for the repository
/// folder's name; case is ignored.
pub const RULES: &[(u8, &[&str])] = &[
    // The icon the project was given for its IDE (JetBrains IDEs show `.idea/icon.svg` or `.png`).
    (0, &[".idea/icon.{svg,png}"]),
    // Tauri's generated set.
    (1, &["src-tauri/icons/{128x128@2x,icon,128x128,Square310x310Logo,Square150x150Logo,32x32}.png", "src-tauri/icons/icon.{ico,icns}"]),
    // An app's icon where its platform keeps it.
    (
        2,
        &[
            // Android: each module's launcher icon, in every density (Flutter, React Native and Capacitor keep the
            // app under android/; Kotlin Multiplatform under composeApp/src/androidMain).
            "{,*/,android/*/}src/main/res/mipmap-*/ic_launcher.{png,webp}",
            "*/src/androidMain/res/mipmap-*/ic_launcher.{png,webp}",
            "{,*/}res/{mipmap,drawable}-*/{ic_launcher,icon}.png",
            "*/Resources/{mipmap,drawable}-*/{ic_launcher,icon,appicon}.png",
            // iOS and macOS asset catalogs (Flutter's ios/Runner and macos/Runner, Capacitor's ios/App/App).
            "{,*/,*/*/,ios/App/App/,Sources/*/Resources/}*.xcassets/AppIcon*.appiconset/*.{png,jpg}",
            "{,*/,Resources/,*/Resources/,resources/,build/,assets/,icons/}*.icns",
            // Electron (electron-builder's build/ and buildResources/, electron-vite's resources/).
            "{build,buildResources,resources,build/icons,electron/resources,electron/assets}/{icon,512x512,256x256}.{png,ico}",
            // Windows (WinUI, UWP) package logos.
            "{,*/}Assets/{Square150x150Logo,Square310x310Logo,Square44x44Logo,StoreLogo}*.png",
            // Linux desktop apps (GNOME, KDE, Flatpak) installing their icon theme files.
            "{,data/,share/,resources/,res/,assets/,packaging/,dist/linux/}icons/hicolor/*/apps/*.{svg,png}",
            // A JetBrains IDE plugin.
            "src/main/resources/META-INF/pluginIcon.svg",
            // A browser extension's icons folder.
            "{,public/,src/,extension/,assets/}icons/{icon128,icon-128,icon_128,128,icon512,icon-512,icon48,icon-48}.png",
        ],
    ),
    // Android's round launcher icon, if a module has only that.
    (3, &["{,*/,android/*/}src/main/res/mipmap-*/ic_launcher_round.{png,webp}", "*/src/androidMain/res/mipmap-*/ic_launcher_round.{png,webp}"]),
    // An icon file by a usual name in a usual folder (Expo's assets/, Electron's, a desktop app's…).
    (
        4,
        &[
            "{,assets/,assets/icon/,assets/icons/,assets/images/,resources/,res/,images/,img/,icons/,icon/,media/,art/,branding/,data/,src/assets/,app/}{icon,app-icon,app_icon,appicon,$name,$name-icon,$name_icon}.{png,svg,ico,icns,webp}",
            "{,assets/,resources/,res/}{app,main}.ico",
        ],
    ),
    // A site's icons, by the names favicon generators and frameworks give them, where each framework serves its
    // files from (public/, static/, Next's app/, Spring's static/, Phoenix's priv/static/…).
    (
        5,
        &["{,public/,public/images/,public/img/,public/icons/,public/assets/,public/static/,static/,static/img/,static/images/,static/icons/,src/,src/assets/,src/app/,src/static/,src/public/,app/,app/assets/images/,web/,web/icons/,www/,wwwroot/,assets/,docs/,docs/public/,docs/static/img/,website/static/img/,site/,public_html/,src/main/resources/static/,src/main/webapp/,priv/static/,priv/static/images/,resources/public/,*/public/,apps/*/public/,packages/*/public/}{apple-touch-icon,apple-touch-icon-precomposed,apple-touch-icon-180x180,apple-icon,icon,android-chrome-512x512,android-chrome-192x192,icon-512,icon-512x512,icon-192,icon-192x192,pwa-512x512,pwa-192x192,logo512,logo192,favicon,favicon-96x96,favicon-32x32,mstile-150x150}.{png,svg,ico}"],
    ),
    // A logo, if it is square (README banners are not).
    (
        6,
        &["{,assets/,assets/images/,assets/img/,assets/logo/,images/,img/,res/,resources/,media/,art/,artwork/,branding/,brand/,logo/,logos/,design/,docs/,docs/images/,docs/img/,docs/assets/,docs/static/,doc/,doc/images/,.github/,.github/images/,.github/assets/,static/,public/,src/assets/}{logo,logo-square,logo_square,icon,$name,$name-logo,$name_logo,logo-$name,logo_$name,$name-icon,$name_icon}.{png,svg,webp,ico}"],
    ),
];

/// Folders a `*` never stands for: what tools generate or download, where nobody keeps the project's own icon.
const SKIPPED: &[&str] = &[
    "node_modules", "build", "dist", "out", "target", "pods", "vendor", "deriveddata", "bin", "obj", "venv", "__pycache__", "third_party",
    "thirdparty", "external", "carthage", "deps", "_build", "coverage", "tmp", "temp", "logs",
];

/// Files larger than this are not icons (or not worth reading for one).
pub const LARGEST: u64 = 5 << 20;

/// What a candidate is, from its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Png,
    Ico,
    Icns,
    Webp,
    Jpeg,
    Svg,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// From the repository's root, with `/`.
    pub path: String,
    pub tier: u8,
    pub kind: Kind,
    /// Its pixel size where the file says it (the largest image of an .ico).
    pub size: Option<(u32, u32)>,
}

// MARK: - Looking

/// The icon files of the repository at `root`, best first.
pub fn candidates(root: &Path) -> Vec<Candidate> {
    let mut finder = Finder::new(root);
    let mut found: Vec<(Candidate, usize)> = Vec::new();
    let mut seen = HashSet::new();
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut add = |path: String, tier: u8, found: &mut Vec<(Candidate, usize)>| {
        if !seen.insert(path.to_lowercase()) {
            return;
        }
        if let Some(candidate) = examine(root, &path, tier) {
            let order = found.len();
            found.push((candidate, order));
        }
    };
    for (tier, patterns) in RULES {
        if *tier == 1 {
            for path in declared(root, &mut finder) {
                add(path, 1, &mut found);
            }
        }
        if *tier == 5 {
            for path in declared_for_the_web(root) {
                add(path, 5, &mut found);
            }
        }
        for pattern in *patterns {
            for expanded in expand(&pattern.replace("$name", &name)) {
                for path in finder.files(&expanded) {
                    add(path, *tier, &mut found);
                }
            }
        }
    }
    found.sort_by_key(|(c, order)| (c.tier, fit(c), *order));
    found.into_iter().map(|(c, _)| c).collect()
}

/// How badly a candidate's size suits a 24-point mark (lower is better): about 128 pixels is best, a vector image
/// always suits, and anything under 64 pixels comes after every bigger one.
pub fn fit(candidate: &Candidate) -> u32 {
    if candidate.kind == Kind::Svg {
        return 0;
    }
    match candidate.size {
        None => 500,
        Some((w, h)) => {
            let side = w.min(h);
            if side >= 64 {
                side.abs_diff(128)
            } else {
                1000 + (64 - side) * 10
            }
        }
    }
}

/// The candidate in a file, if it is an image of a kind we read and could be an icon (square enough, not tiny).
pub fn examine(root: &Path, path: &str, tier: u8) -> Option<Candidate> {
    use std::io::Read;
    let full = root.join(path);
    let meta = std::fs::metadata(&full).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > LARGEST {
        return None;
    }
    let mut head = Vec::with_capacity(4096);
    std::fs::File::open(&full).ok()?.take(4096).read_to_end(&mut head).ok()?;
    let (kind, size) = describe(&head)?;
    if let Some((w, h)) = size {
        let (short, long) = (w.min(h), w.max(h));
        if short < 16 || long as f64 > short as f64 * 1.25 {
            return None;
        }
    }
    Some(Candidate { path: path.to_string(), tier, kind, size })
}

/// The kind of image `head` (a file's first bytes) starts, and its pixel size where that is in the header.
pub fn describe(head: &[u8]) -> Option<(Kind, Option<(u32, u32)>)> {
    let be32 = |i: usize| head.get(i..i + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let le16 = |i: usize| head.get(i..i + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as u32);
    let le24 = |i: usize| head.get(i..i + 3).map_or(0, |b| b[0] as u32 | (b[1] as u32) << 8 | (b[2] as u32) << 16);
    let at = |offset: usize, bytes: &[u8]| head.get(offset..offset + bytes.len()) == Some(bytes);
    if at(0, b"\x89PNG\r\n\x1a\n") {
        let (w, h) = (be32(16), be32(20));
        return (w > 0 && h > 0).then_some((Kind::Png, Some((w, h))));
    }
    if at(0, &[0, 0, 1, 0]) {
        let count = le16(4) as usize;
        let mut best: Option<(u32, u32)> = None;
        for i in 0..count {
            let Some(entry) = head.get(6 + 16 * i..6 + 16 * (i + 1)) else { break };
            let side = |b: u8| if b == 0 { 256 } else { b as u32 };
            let (w, h) = (side(entry[0]), side(entry[1]));
            if best.is_none_or(|(bw, bh)| w * h > bw * bh) {
                best = Some((w, h));
            }
        }
        return best.map(|size| (Kind::Ico, Some(size)));
    }
    if at(0, b"icns") {
        return Some((Kind::Icns, None));
    }
    if at(0, b"RIFF") && at(8, b"WEBP") {
        if at(12, b"VP8 ") && head.len() >= 30 {
            return Some((Kind::Webp, Some((le16(26) & 0x3FFF, le16(28) & 0x3FFF))));
        }
        if at(12, b"VP8L") && head.len() >= 25 {
            let bits = u32::from_le_bytes([head[21], head[22], head[23], head[24]]);
            return Some((Kind::Webp, Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))));
        }
        if at(12, b"VP8X") && head.len() >= 30 {
            return Some((Kind::Webp, Some((le24(24) + 1, le24(27) + 1))));
        }
        return Some((Kind::Webp, None));
    }
    if at(0, &[0xFF, 0xD8, 0xFF]) {
        return Some((Kind::Jpeg, None));
    }
    String::from_utf8_lossy(head).to_lowercase().contains("<svg").then_some((Kind::Svg, None))
}

// MARK: - Icons a project's files name

/// Icons the project's own settings name: Expo's app.json, a VS Code extension's or electron-builder's package.json,
/// a browser extension's manifest, Godot's project.godot, a .NET project's ApplicationIcon, flutter_launcher_icons in
/// pubspec.yaml.
fn declared(root: &Path, finder: &mut Finder) -> Vec<String> {
    let mut paths = Vec::new();
    for file in ["app.json", "app.config.json"] {
        let Some(json) = json(root, file) else { continue };
        let expo = json.get("expo").unwrap_or(&json);
        if let Some(icon) = expo.get("icon").and_then(Json::as_str) {
            paths.extend(resolved(root, icon, ""));
        }
    }
    if let Some(package) = json(root, "package.json") {
        if package.get("engines").and_then(|e| e.get("vscode")).is_some() {
            if let Some(icon) = package.get("icon").and_then(Json::as_str) {
                paths.extend(resolved(root, icon, ""));
            }
        }
        if let Some(icon) = package.get("build").and_then(|b| b.get("icon")).and_then(Json::as_str) {
            paths.extend(resolved(root, icon, ""));
        }
    }
    for dir in ["", "src/", "public/", "extension/", "app/", "static/"] {
        let Some(manifest) = json(root, &format!("{dir}manifest.json")) else { continue };
        if manifest.get("manifest_version").is_none() {
            continue;
        }
        let mut names: Vec<String> = Vec::new();
        if let Some(Json::Object(icons)) = manifest.get("icons") {
            let mut sized: Vec<(u32, &str)> = icons.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.parse().unwrap_or(0), s))).collect();
            sized.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
            names.extend(sized.into_iter().map(|(_, s)| s.to_string()));
        }
        for key in ["action", "browser_action", "page_action"] {
            match manifest.get(key).and_then(|a| a.get("default_icon")) {
                Some(Json::String(icon)) => names.push(icon.clone()),
                Some(Json::Object(icons)) => names.extend(icons.iter().filter_map(|(_, v)| v.as_str().map(str::to_string))),
                _ => {}
            }
        }
        for name in names {
            paths.extend(resolved(root, &name, dir));
            if dir != "public/" {
                paths.extend(resolved(root, &name, "public/"));
            }
        }
    }
    let godot = regex_lite::Regex::new(r#"(?i)config/icon\s*=\s*"res://([^"]+)""#).unwrap();
    for file in finder.files("project.godot").into_iter().chain(finder.files("*/project.godot")) {
        if let Some(icon) = text(root, &file).and_then(|t| godot.captures(&t).map(|c| c[1].to_string())) {
            paths.extend(resolved(root, &icon, directory(&file)));
        }
    }
    let dotnet = regex_lite::Regex::new(r"(?i)<ApplicationIcon>\s*([^<]+?)\s*</ApplicationIcon>").unwrap();
    // At the root, in folders of their own there, or in those of a solution's src/ (#183).
    for file in ["*.csproj", "*/*.csproj", "src/*/*.csproj"].iter().flat_map(|pattern| finder.files(pattern)) {
        if let Some(icon) = text(root, &file).and_then(|t| dotnet.captures(&t).map(|c| c[1].replace('\\', "/"))) {
            paths.extend(resolved(root, &icon, directory(&file)));
        }
    }
    let flutter = regex_lite::Regex::new(r#"(?mi)^\s*image_path(?:_android|_ios)?\s*:\s*["']?([^"'#\n]+?)["']?\s*(?:#.*)?$"#).unwrap();
    if let Some(icon) = text(root, "pubspec.yaml").and_then(|t| flutter.captures(&t).map(|c| c[1].to_string())) {
        paths.extend(resolved(root, &icon, ""));
    }
    paths
}

/// A site's icons as its pages and web app manifests name them.
fn declared_for_the_web(root: &Path) -> Vec<String> {
    let mut paths = Vec::new();
    let link = regex_lite::Regex::new(r"(?i)<link\b[^>]*>").unwrap();
    let rel = regex_lite::Regex::new(r#"(?i)\brel\s*=\s*["']([^"']+)["']"#).unwrap();
    let href = regex_lite::Regex::new(r#"(?i)\bhref\s*=\s*["']([^"']+)["']"#).unwrap();
    for dir in ["", "public/", "src/", "web/", "app/", "static/", "www/", "wwwroot/", "client/", "frontend/"] {
        let Some(page) = text(root, &format!("{dir}index.html")) else { continue };
        for tag in link.find_iter(&page).map(|m| m.as_str()) {
            let Some(kinds) = rel.captures(tag).map(|c| c[1].to_lowercase()) else { continue };
            if !kinds.split_whitespace().any(|k| matches!(k, "icon" | "apple-touch-icon" | "apple-touch-icon-precomposed")) {
                continue;
            }
            if let Some(target) = href.captures(tag) {
                paths.extend(served_from(root, &target[1], dir));
            }
        }
    }
    for dir in ["", "public/", "static/", "web/", "src/", "app/", "www/", "wwwroot/"] {
        for file in ["manifest.json", "site.webmanifest", "manifest.webmanifest"] {
            let Some(manifest) = json(root, &format!("{dir}{file}")) else { continue };
            if manifest.get("manifest_version").is_some() {
                continue;
            }
            if let Some(Json::Array(icons)) = manifest.get("icons") {
                for source in icons.iter().filter_map(|i| i.get("src").and_then(Json::as_str)) {
                    paths.extend(served_from(root, source, dir));
                }
            }
        }
    }
    paths
}

/// Where a page's link to `href` is served from: next to the page, or (an absolute path) from the folder a web
/// framework serves its files from.
fn served_from(root: &Path, href: &str, dir: &str) -> Vec<String> {
    let link = href.replace("%PUBLIC_URL%", "");
    let link = link.split(['?', '#']).next().unwrap_or_default();
    if link.is_empty() || link.contains("://") || link.starts_with("//") || link.starts_with("data:") || link.contains('{') {
        return Vec::new();
    }
    if let Some(path) = link.strip_prefix('/') {
        let path = path.trim_start_matches('/');
        let public = format!("{dir}public/");
        return [public.as_str(), "public/", "static/", dir, ""].iter().flat_map(|base| resolved(root, path, base)).collect();
    }
    let mut paths = resolved(root, link, dir);
    if dir.is_empty() {
        paths.extend(resolved(root, link, "public/"));
    }
    paths
}

/// `path` as written in a file in `dir`, from the root; nothing if it leads out of the repository or is not there.
fn resolved(root: &Path, path: &str, dir: &str) -> Vec<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    let path = path.replace('\\', "/");
    for part in path.split('/').filter(|p| !p.is_empty()) {
        match part {
            "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Vec::new();
                }
            }
            _ => parts.push(part),
        }
    }
    let joined = parts.join("/");
    if joined.is_empty() || !root.join(&joined).is_file() {
        return Vec::new();
    }
    vec![joined]
}

fn directory(path: &str) -> &str {
    path.rfind('/').map_or("", |slash| &path[..=slash])
}

fn text(root: &Path, path: &str) -> Option<String> {
    let full = root.join(path);
    if std::fs::metadata(&full).ok()?.len() > 1 << 20 {
        return None;
    }
    std::fs::read_to_string(full).ok()
}

fn json(root: &Path, path: &str) -> Option<Json> {
    Json::parse(&text(root, path)?)
}

// MARK: - Patterns

/// Every spelling of a pattern's `{a,b}` choices.
pub fn expand(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else { return vec![pattern.to_string()] };
    let Some(close) = pattern[open..].find('}').map(|c| open + c) else { return vec![pattern.to_string()] };
    let (head, tail) = (&pattern[..open], &pattern[close + 1..]);
    pattern[open + 1..close].split(',').flat_map(|choice| expand(&format!("{head}{choice}{tail}"))).collect()
}

/// Whether `name` matches a pattern segment, `*` standing for any run of characters; case is ignored.
pub fn wildcard(segment: &str, name: &str) -> bool {
    let pattern: Vec<char> = segment.to_lowercase().chars().collect();
    let text: Vec<char> = name.to_lowercase().chars().collect();
    let (mut p, mut t, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while t < text.len() {
        if p < pattern.len() && pattern[p] != '*' && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            mark = t;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

/// Lists folders once per look, and finds the files a pattern matches.
struct Finder<'a> {
    root: &'a Path,
    listings: HashMap<String, Vec<(String, bool)>>,
}

impl<'a> Finder<'a> {
    fn new(root: &'a Path) -> Self {
        Finder { root, listings: HashMap::new() }
    }

    fn entries(&mut self, dir: &str) -> &[(String, bool)] {
        let root = self.root;
        self.listings.entry(dir.to_string()).or_insert_with(|| {
            let mut listed: Vec<(String, bool)> = std::fs::read_dir(root.join(dir))
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir())))
                        .collect()
                })
                .unwrap_or_default();
            listed.sort();
            listed
        })
    }

    /// The files `pattern` (no `{}` left) matches, from the root.
    fn files(&mut self, pattern: &str) -> Vec<String> {
        let segments: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
        let mut dirs = vec![String::new()];
        for (index, segment) in segments.iter().enumerate() {
            let last = index == segments.len() - 1;
            let mut next = Vec::new();
            for dir in &dirs {
                let hits: Vec<String> = self
                    .entries(dir)
                    .iter()
                    .filter(|(name, is_dir)| {
                        *is_dir != last
                            && wildcard(segment, name)
                            && (segment.starts_with('.') || !name.starts_with('.'))
                            && (*segment != "*" || !SKIPPED.contains(&name.to_lowercase().as_str()))
                    })
                    .take(64)
                    .map(|(name, _)| format!("{dir}{name}{}", if last { "" } else { "/" }))
                    .collect();
                next.extend(hits);
            }
            dirs = next;
            if dirs.is_empty() {
                break;
            }
        }
        dirs
    }
}

// MARK: - The picture

/// The repository's icon as small PNG bytes, by `thumbnail` (which reads a file's bytes and returns its picture at
/// most `pixels` on a side, or None when it cannot read it). Without one, the best candidate's own bytes, its best
/// image if it is an .ico.
pub fn picture(root: &Path, pixels: u32, thumbnail: Option<&crate::platform::Thumbnailer>) -> Vec<Vec<u8>> {
    let mut pictures = Vec::new();
    for candidate in candidates(root) {
        let Ok(bytes) = std::fs::read(root.join(&candidate.path)) else { continue };
        // An .ico's best image, when it is a PNG: not every decoder picks the largest of its sizes.
        let bytes = match candidate.kind {
            Kind::Ico => crate::paint::png_in_ico(&bytes, pixels).map(<[u8]>::to_vec).unwrap_or(bytes),
            _ => bytes,
        };
        match thumbnail {
            Some(make) => {
                if let Some(small) = make(&bytes, pixels) {
                    return vec![small];
                }
            }
            None => {
                pictures.push(bytes);
                if pictures.len() >= 3 {
                    break;
                }
            }
        }
    }
    pictures
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(root: &Path, path: &str, w: u32, h: u32) {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(w.to_be_bytes());
        bytes.extend(h.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0]);
        write(root, path, &bytes);
    }

    fn write(root: &Path, path: &str, bytes: &[u8]) {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, bytes).unwrap();
    }

    fn found(root: &Path) -> Vec<String> {
        candidates(root).into_iter().map(|c| c.path).collect()
    }

    fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("weather-app");
        std::fs::create_dir_all(&root).unwrap();
        (dir, root)
    }

    #[test]
    fn patterns_spell_out_their_choices_and_match_any_case() {
        assert_eq!(expand("{,a/}x.{png,ico}"), ["x.png", "x.ico", "a/x.png", "a/x.ico"]);
        assert!(wildcard("mipmap-*", "MIPMAP-xxhdpi"));
        assert!(wildcard("AppIcon*.appiconset", "AppIcon.appiconset"));
        assert!(wildcard("*.png", "Icon-App-60x60@2x.png"));
        assert!(!wildcard("mipmap-*", "drawable-hdpi"));
    }

    #[test]
    fn an_android_apps_launcher_icon_in_the_density_that_suits_the_list() {
        let (_dir, root) = repo();
        for (density, size) in [("mdpi", 48), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)] {
            png(&root, &format!("app/src/main/res/mipmap-{density}/ic_launcher.png"), size, size);
        }
        write(&root, "app/src/main/res/mipmap-anydpi-v26/ic_launcher.xml", b"<adaptive-icon/>");
        let found = found(&root);
        assert_eq!(found.first().map(String::as_str), Some("app/src/main/res/mipmap-xxhdpi/ic_launcher.png"));
        assert_eq!(found.last().map(String::as_str), Some("app/src/main/res/mipmap-mdpi/ic_launcher.png"), "under 64 pixels comes last");
    }

    #[test]
    fn app_icons_come_before_a_sites_and_the_ides_icon_before_all() {
        let (_dir, root) = repo();
        png(&root, "public/apple-touch-icon.png", 180, 180);
        png(&root, "ios/Runner/Assets.xcassets/AppIcon.appiconset/Icon-App-1024x1024@1x.png", 1024, 1024);
        assert_eq!(found(&root)[0], "ios/Runner/Assets.xcassets/AppIcon.appiconset/Icon-App-1024x1024@1x.png");
        write(&root, ".idea/icon.svg", br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
        assert_eq!(found(&root)[0], ".idea/icon.svg");
    }

    #[test]
    fn icons_the_projects_files_name() {
        let (_dir, root) = repo();
        png(&root, "assets/images/app-icon.png", 1024, 1024);
        write(&root, "app.json", br#"{"expo": {"name": "Weather", "icon": "./assets/images/app-icon.png"}}"#);
        assert_eq!(found(&root), ["assets/images/app-icon.png"]);

        std::fs::remove_file(root.join("app.json")).unwrap();
        write(&root, "Weather/Assets/weather.ico", &[0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 22, 0, 0, 0]);
        write(&root, "Weather/Weather.csproj", br"<Project><PropertyGroup><ApplicationIcon>Assets\weather.ico</ApplicationIcon></PropertyGroup></Project>");
        assert_eq!(found(&root)[0], "Weather/Assets/weather.ico");

        write(&root, "game/project.godot", b"[application]\nconfig/icon=\"res://art/icon.svg\"\n");
        write(&root, "game/art/icon.svg", br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
        write(&root, "manifest.json", br#"{"manifest_version": 3, "icons": {"16": "icons/i16.png", "128": "icons/i128.png"}}"#);
        png(&root, "icons/i16.png", 16, 16);
        png(&root, "icons/i128.png", 128, 128);
        // Equally good: in the order the files that name them are read.
        assert_eq!(found(&root)[..3], ["icons/i128.png", "game/art/icon.svg", "Weather/Assets/weather.ico"]);
    }

    /// A solution with its projects in src/ (#183): the one that names an icon, not the library or the tests beside it.
    #[test]
    fn a_dotnet_solution_with_its_projects_in_src() {
        let (_dir, root) = repo();
        write(&root, "Weather.sln", b"");
        write(&root, "src/Weather.Core/Weather.Core.csproj", b"<Project><PropertyGroup /></Project>");
        write(&root, "src/Weather/Weather.csproj", br"<Project><PropertyGroup><ApplicationIcon>Resources\sun.ico</ApplicationIcon></PropertyGroup></Project>");
        write(&root, "src/Weather/Resources/sun.ico", &[0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 22, 0, 0, 0]);
        assert_eq!(found(&root), ["src/Weather/Resources/sun.ico"]);
    }

    #[test]
    fn a_sites_icon_as_its_page_links_it() {
        let (_dir, root) = repo();
        write(
            &root,
            "index.html",
            br#"<html><head><link rel="icon" type="image/svg+xml" href="/brand.svg?v=2"><link rel="stylesheet" href="/x.css"></head></html>"#,
        );
        write(&root, "public/brand.svg", br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
        write(&root, "public/favicon.ico", &[0, 0, 1, 0, 1, 0, 32, 32, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 22, 0, 0, 0]);
        assert_eq!(found(&root), ["public/brand.svg", "public/favicon.ico"]);
    }

    #[test]
    fn what_cannot_be_a_projects_icon_is_passed_over() {
        let (_dir, root) = repo();
        png(&root, "docs/logo.png", 1200, 300); // a README banner
        write(&root, "public/favicon.ico", b""); // Laravel's empty one
        png(&root, "node_modules/pkg/src/main/res/mipmap-xxhdpi/ic_launcher.png", 144, 144); // someone else's
        png(&root, "assets/icon.png", 8, 8); // too small to be one
        write(&root, "icon.png", b"not a picture");
        assert!(found(&root).is_empty());
        assert!(picture(&root, 96, None).is_empty());
    }

    #[test]
    fn without_a_thumbnailer_the_best_image_of_an_ico_is_taken() {
        let (_dir, root) = repo();
        let small = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x10\0\0\0\x10\x08\x06\0\0\0".to_vec();
        let big = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x80\0\0\0\x80\x08\x06\0\0\0".to_vec();
        let mut ico = vec![0, 0, 1, 0, 2, 0];
        let first = 6 + 32;
        for (side, len, offset) in [(16u8, small.len(), first), (128u8, big.len(), first + small.len())] {
            ico.extend([side, side, 0, 0, 1, 0, 32, 0]);
            ico.extend((len as u32).to_le_bytes());
            ico.extend((offset as u32).to_le_bytes());
        }
        ico.extend(&small);
        ico.extend(&big);
        write(&root, "public/favicon.ico", &ico);
        assert_eq!(picture(&root, 96, None), std::slice::from_ref(&big));
        let thumbnail: crate::platform::Thumbnailer = std::sync::Arc::new(|bytes: &[u8], pixels: u32| Some(format!("{} {pixels}", bytes.len()).into_bytes()));
        assert_eq!(picture(&root, 96, Some(&thumbnail)), [format!("{} 96", big.len()).into_bytes()]);
    }
}
