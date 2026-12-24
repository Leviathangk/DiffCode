import AppKit
import ImageIO

/// A project's own icon, for the project list in place of its monogram: the icon its IDE was given, its app's icon
/// (Android, iOS and macOS, Flutter, React Native, Electron, Tauri, .NET, Godot, a browser or editor extension…), its
/// site's favicon, or failing those a logo. Looked for only where each kind of project keeps it, never by walking the
/// repository; the Windows and Linux apps look in the same places (`project_icon.rs`).
enum ProjectIcon {
    /// Where to look, by tier (a lower tier wins outright; within one, the size that suits the list best). Paths are
    /// from the repository's root: `*` stands for any part of one name, `{a,b}` for either, `$name` for the
    /// repository folder's name; case is ignored.
    static let rules: [(tier: Int, patterns: [String])] = [
        // The icon the project was given for its IDE (JetBrains IDEs show `.idea/icon.svg` or `.png`).
        (0, [".idea/icon.{svg,png}"]),
        // Tauri's generated set.
        (1, ["src-tauri/icons/{128x128@2x,icon,128x128,Square310x310Logo,Square150x150Logo,32x32}.png", "src-tauri/icons/icon.{ico,icns}"]),
        // An app's icon where its platform keeps it.
        (2, [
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
        ]),
        // Android's round launcher icon, if a module has only that.
        (3, ["{,*/,android/*/}src/main/res/mipmap-*/ic_launcher_round.{png,webp}", "*/src/androidMain/res/mipmap-*/ic_launcher_round.{png,webp}"]),
        // An icon file by a usual name in a usual folder (Expo's assets/, Electron's, a desktop app's…).
        (4, [
            "{,assets/,assets/icon/,assets/icons/,assets/images/,resources/,res/,images/,img/,icons/,icon/,media/,art/,branding/,data/,src/assets/,app/}{icon,app-icon,app_icon,appicon,$name,$name-icon,$name_icon}.{png,svg,ico,icns,webp}",
            "{,assets/,resources/,res/}{app,main}.ico",
        ]),
        // A site's icons, by the names favicon generators and frameworks give them, where each framework serves
        // its files from (public/, static/, Next's app/, Spring's static/, Phoenix's priv/static/…).
        (5, [
            "{,public/,public/images/,public/img/,public/icons/,public/assets/,public/static/,static/,static/img/,static/images/,static/icons/,src/,src/assets/,src/app/,src/static/,src/public/,app/,app/assets/images/,web/,web/icons/,www/,wwwroot/,assets/,docs/,docs/public/,docs/static/img/,website/static/img/,site/,public_html/,src/main/resources/static/,src/main/webapp/,priv/static/,priv/static/images/,resources/public/,*/public/,apps/*/public/,packages/*/public/}{apple-touch-icon,apple-touch-icon-precomposed,apple-touch-icon-180x180,apple-icon,icon,android-chrome-512x512,android-chrome-192x192,icon-512,icon-512x512,icon-192,icon-192x192,pwa-512x512,pwa-192x192,logo512,logo192,favicon,favicon-96x96,favicon-32x32,mstile-150x150}.{png,svg,ico}",
        ]),
        // A logo, if it is square (README banners are not).
        (6, [
            "{,assets/,assets/images/,assets/img/,assets/logo/,images/,img/,res/,resources/,media/,art/,artwork/,branding/,brand/,logo/,logos/,design/,docs/,docs/images/,docs/img/,docs/assets/,docs/static/,doc/,doc/images/,.github/,.github/images/,.github/assets/,static/,public/,src/assets/}{logo,logo-square,logo_square,icon,$name,$name-logo,$name_logo,logo-$name,logo_$name,$name-icon,$name_icon}.{png,svg,webp,ico}",
        ]),
    ]

    /// Folders a `*` never stands for: what tools generate or download, where nobody keeps the project's own icon.
    static let skipped: Set<String> = [
        "node_modules", "build", "dist", "out", "target", "pods", "vendor", "deriveddata", "bin", "obj", "venv",
        "__pycache__", "third_party", "thirdparty", "external", "carthage", "deps", "_build", "coverage", "tmp", "temp", "logs",
    ]

    /// The most pixels an icon is kept at: a 24-point mark at twice the scale, with room for a larger interface.
    static let pixels = 96

    /// Files larger than this are not icons (or not worth reading for one).
    static let largest = 5 << 20

    /// What a candidate is, from its first bytes.
    enum Kind: Equatable { case png, ico, icns, webp, jpeg, svg }

    struct Candidate: Equatable {
        var path: String
        var tier: Int
        var kind: Kind
        /// Its pixel size where the file says it (the largest image of an .ico).
        var size: (width: Int, height: Int)?

        static func == (a: Candidate, b: Candidate) -> Bool {
            a.path == b.path && a.tier == b.tier && a.kind == b.kind && a.size?.width == b.size?.width && a.size?.height == b.size?.height
        }
    }

    // MARK: Looking

    /// The icon files of the repository at `root`, best first (paths from the root).
    static func candidates(in root: URL) -> [Candidate] {
        var finder = Finder(root: root)
        var found: [(Candidate, Int)] = []
        var seen = Set<String>()
        func add(_ path: String, tier: Int) {
            let key = path.lowercased()
            guard !seen.contains(key) else { return }
            seen.insert(key)
            guard let candidate = examine(path, tier: tier, in: root) else { return }
            found.append((candidate, found.count))
        }
        let name = root.lastPathComponent
        for (tier, patterns) in rules {
            if tier == 1 { declared(in: root, finder: &finder).forEach { add($0, tier: 1) } }
            if tier == 5 { declaredForTheWeb(in: root, finder: &finder).forEach { add($0, tier: 5) } }
            for pattern in patterns {
                for expanded in expand(pattern.replacingOccurrences(of: "$name", with: name)) {
                    finder.files(matching: expanded).forEach { add($0, tier: tier) }
                }
            }
        }
        return found.sorted { a, b in
            (a.0.tier, fit(a.0), a.1) < (b.0.tier, fit(b.0), b.1)
        }.map(\.0)
    }

    /// How badly a candidate's size suits a 24-point mark (lower is better): about 128 pixels is best, a vector
    /// image always suits, and anything under 64 pixels comes after every bigger one.
    static func fit(_ candidate: Candidate) -> Int {
        if candidate.kind == .svg { return 0 }
        guard let size = candidate.size else { return 500 }
        let side = min(size.width, size.height)
        return side >= 64 ? abs(side - 128) : 1000 + (64 - side) * 10
    }

    /// The candidate in a file, if it is an image of a kind we read and could be an icon (square enough, not tiny).
    static func examine(_ path: String, tier: Int, in root: URL) -> Candidate? {
        let url = root.appendingPathComponent(path)
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: url.path),
              (attributes[.type] as? FileAttributeType) == .typeRegular,
              let length = attributes[.size] as? Int, length > 0, length <= largest,
              let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard let head = try? handle.read(upToCount: 4096) else { return nil }
        guard let (kind, size) = describe([UInt8](head)) else { return nil }
        if let size {
            let (short, long) = (min(size.width, size.height), max(size.width, size.height))
            guard short >= 16, Double(long) <= Double(short) * 1.25 else { return nil }
        }
        return Candidate(path: path, tier: tier, kind: kind, size: size)
    }

    /// The kind of image `head` (a file's first bytes) starts, and its pixel size where that is in the header.
    static func describe(_ head: [UInt8]) -> (Kind, (width: Int, height: Int)?)? {
        func be32(_ i: Int) -> Int { head.count >= i + 4 ? Int(head[i]) << 24 | Int(head[i + 1]) << 16 | Int(head[i + 2]) << 8 | Int(head[i + 3]) : 0 }
        func le16(_ i: Int) -> Int { head.count >= i + 2 ? Int(head[i]) | Int(head[i + 1]) << 8 : 0 }
        func le24(_ i: Int) -> Int { head.count >= i + 3 ? Int(head[i]) | Int(head[i + 1]) << 8 | Int(head[i + 2]) << 16 : 0 }
        func starts(_ bytes: [UInt8], at offset: Int = 0) -> Bool {
            head.count >= offset + bytes.count && Array(head[offset..<offset + bytes.count]) == bytes
        }
        if starts([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
            let (w, h) = (be32(16), be32(20))
            return w > 0 && h > 0 ? (.png, (w, h)) : nil
        }
        if starts([0, 0, 1, 0]) {
            let count = le16(4)
            guard count > 0 else { return nil }
            var best: (Int, Int)?
            for i in 0..<count where head.count >= 6 + 16 * (i + 1) {
                let w = head[6 + 16 * i] == 0 ? 256 : Int(head[6 + 16 * i])
                let h = head[7 + 16 * i] == 0 ? 256 : Int(head[7 + 16 * i])
                if best.map({ w * h > $0.0 * $0.1 }) ?? true { best = (w, h) }
            }
            return best.map { (.ico, ($0.0, $0.1)) }
        }
        if starts(Array("icns".utf8)) { return (.icns, nil) }
        if starts(Array("RIFF".utf8)), starts(Array("WEBP".utf8), at: 8) {
            if starts(Array("VP8 ".utf8), at: 12), head.count >= 30 { return (.webp, (le16(26) & 0x3FFF, le16(28) & 0x3FFF)) }
            if starts(Array("VP8L".utf8), at: 12), head.count >= 25 {
                let bits = Int(head[21]) | Int(head[22]) << 8 | Int(head[23]) << 16 | Int(head[24]) << 24
                return (.webp, ((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
            }
            if starts(Array("VP8X".utf8), at: 12), head.count >= 30 { return (.webp, (le24(24) + 1, le24(27) + 1)) }
            return (.webp, nil)
        }
        if starts([0xFF, 0xD8, 0xFF]) { return (.jpeg, nil) }
        if let text = String(bytes: head, encoding: .utf8) ?? String(bytes: head, encoding: .isoLatin1),
           text.range(of: "<svg", options: .caseInsensitive) != nil {
            return (.svg, nil)
        }
        return nil
    }

    // MARK: Icons a project's files name

    /// Icons the project's own settings name: Expo's app.json, a VS Code extension's or electron-builder's
    /// package.json, a browser extension's manifest, Godot's project.godot, a .NET project's ApplicationIcon,
    /// flutter_launcher_icons in pubspec.yaml.
    static func declared(in root: URL, finder: inout Finder) -> [String] {
        var paths: [String] = []
        for file in ["app.json", "app.config.json"] {
            guard let json = jsonObject(root, file) else { continue }
            let expo = json["expo"] as? [String: Any] ?? json
            if let icon = expo["icon"] as? String { paths += resolved(icon, from: "", in: root) }
        }
        if let package = jsonObject(root, "package.json") {
            if (package["engines"] as? [String: Any])?["vscode"] != nil, let icon = package["icon"] as? String {
                paths += resolved(icon, from: "", in: root)
            }
            if let icon = (package["build"] as? [String: Any])?["icon"] as? String { paths += resolved(icon, from: "", in: root) }
        }
        for dir in ["", "src/", "public/", "extension/", "app/", "static/"] {
            guard let manifest = jsonObject(root, dir + "manifest.json"), manifest["manifest_version"] != nil else { continue }
            var names: [String] = []
            if let icons = manifest["icons"] as? [String: String] { names += icons.sorted { (Int($0.key) ?? 0) > (Int($1.key) ?? 0) }.map(\.value) }
            for key in ["action", "browser_action", "page_action"] {
                let icon = (manifest[key] as? [String: Any])?["default_icon"]
                if let icon = icon as? String { names.append(icon) }
                if let icons = icon as? [String: String] { names += icons.values }
            }
            for name in names {
                paths += resolved(name, from: dir, in: root)
                if dir != "public/" { paths += resolved(name, from: "public/", in: root) }
            }
        }
        for file in finder.files(matching: "project.godot") + finder.files(matching: "*/project.godot") {
            guard let text = text(root, file), let icon = firstMatch(#"config/icon\s*=\s*"res://([^"]+)""#, in: text) else { continue }
            paths += resolved(icon, from: directory(of: file), in: root)
        }
        // At the root, in folders of their own there, or in those of a solution's src/ (#183).
        for file in ["*.csproj", "*/*.csproj", "src/*/*.csproj"].flatMap({ finder.files(matching: $0) }) {
            guard let text = text(root, file), let icon = firstMatch(#"<ApplicationIcon>\s*([^<]+?)\s*</ApplicationIcon>"#, in: text) else { continue }
            paths += resolved(icon.replacingOccurrences(of: "\\", with: "/"), from: directory(of: file), in: root)
        }
        if let text = text(root, "pubspec.yaml"), let icon = firstMatch(#"(?m)^\s*image_path(?:_android|_ios)?\s*:\s*["']?([^"'#\n]+?)["']?\s*(?:#.*)?$"#, in: text) {
            paths += resolved(icon, from: "", in: root)
        }
        return paths
    }

    /// A site's icons as its pages and web app manifests name them.
    static func declaredForTheWeb(in root: URL, finder: inout Finder) -> [String] {
        var paths: [String] = []
        let pageDirs = ["", "public/", "src/", "web/", "app/", "static/", "www/", "wwwroot/", "client/", "frontend/"]
        for dir in pageDirs {
            guard let page = text(root, dir + "index.html") else { continue }
            for tag in matches(#"<link\b[^>]*>"#, in: page) {
                guard let rel = firstMatch(#"\brel\s*=\s*["']([^"']+)["']"#, in: tag)?.lowercased(),
                      rel.split(separator: " ").contains(where: { $0 == "icon" || $0 == "apple-touch-icon" || $0 == "apple-touch-icon-precomposed" }),
                      let href = firstMatch(#"\bhref\s*=\s*["']([^"']+)["']"#, in: tag) else { continue }
                paths += servedFrom(href, page: dir, in: root)
            }
        }
        for dir in ["", "public/", "static/", "web/", "src/", "app/", "www/", "wwwroot/"] {
            for file in ["manifest.json", "site.webmanifest", "manifest.webmanifest"] {
                guard let manifest = jsonObject(root, dir + file), manifest["manifest_version"] == nil,
                      let icons = manifest["icons"] as? [[String: Any]] else { continue }
                for icon in icons {
                    if let source = icon["src"] as? String { paths += servedFrom(source, page: dir, in: root) }
                }
            }
        }
        return paths
    }

    /// Where a page's link to `href` is served from: next to the page, or (an absolute path) from the folder a web
    /// framework serves its files from.
    static func servedFrom(_ href: String, page dir: String, in root: URL) -> [String] {
        var link = href.replacingOccurrences(of: "%PUBLIC_URL%", with: "")
        if let cut = link.firstIndex(where: { $0 == "?" || $0 == "#" }) { link = String(link[..<cut]) }
        guard !link.isEmpty, !link.contains("://"), !link.hasPrefix("//"), !link.hasPrefix("data:"), !link.contains("{") else { return [] }
        if link.hasPrefix("/") {
            let path = String(link.drop(while: { $0 == "/" }))
            return [dir + "public/", "public/", "static/", dir, ""].flatMap { resolved(path, from: $0, in: root) }
        }
        return resolved(link, from: dir, in: root) + (dir.isEmpty ? resolved(link, from: "public/", in: root) : [])
    }

    /// `path` as written in a file in `dir`, from the root; nothing if it leads out of the repository or is not there.
    static func resolved(_ path: String, from dir: String, in root: URL) -> [String] {
        var parts = dir.split(separator: "/").map(String.init)
        for part in path.replacingOccurrences(of: "\\", with: "/").split(separator: "/") {
            switch part {
            case ".": continue
            case "..": if parts.popLast() == nil { return [] }
            default: parts.append(String(part))
            }
        }
        let joined = parts.joined(separator: "/")
        guard !joined.isEmpty else { return [] }
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: root.appendingPathComponent(joined).path, isDirectory: &isDirectory),
              !isDirectory.boolValue else { return [] }
        return [joined]
    }

    private static func directory(of path: String) -> String {
        guard let slash = path.lastIndex(of: "/") else { return "" }
        return String(path[...slash])
    }

    private static func text(_ root: URL, _ path: String) -> String? {
        let url = root.appendingPathComponent(path)
        guard let size = (try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? Int, size <= 1 << 20,
              let data = try? Data(contentsOf: url) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    private static func jsonObject(_ root: URL, _ path: String) -> [String: Any]? {
        guard let text = text(root, path), let data = text.data(using: .utf8) else { return nil }
        return (try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed, .json5Allowed])) as? [String: Any]
    }

    private static func matches(_ pattern: String, in text: String) -> [String] {
        guard let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]) else { return [] }
        return regex.matches(in: text, range: NSRange(text.startIndex..., in: text)).compactMap { Range($0.range, in: text).map { String(text[$0]) } }
    }

    private static func firstMatch(_ pattern: String, in text: String) -> String? {
        guard let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]),
              let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
              let range = Range(match.range(at: 1), in: text) else { return nil }
        return String(text[range])
    }

    // MARK: Patterns

    /// Every spelling of a pattern's `{a,b}` choices.
    static func expand(_ pattern: String) -> [String] {
        guard let open = pattern.firstIndex(of: "{"), let close = pattern[open...].firstIndex(of: "}") else { return [pattern] }
        let head = String(pattern[..<open])
        let tail = String(pattern[pattern.index(after: close)...])
        return pattern[pattern.index(after: open)..<close].split(separator: ",", omittingEmptySubsequences: false)
            .flatMap { choice in expand(head + choice + tail) }
    }

    /// Whether `name` matches a pattern segment, `*` standing for any run of characters; case is ignored.
    static func wildcard(_ segment: String, matches name: String) -> Bool {
        let pattern = Array(segment.lowercased()), text = Array(name.lowercased())
        var (p, t, star, mark) = (0, 0, -1, 0)
        while t < text.count {
            if p < pattern.count, pattern[p] != "*", pattern[p] == text[t] {
                p += 1; t += 1
            } else if p < pattern.count, pattern[p] == "*" {
                star = p; mark = t; p += 1
            } else if star >= 0 {
                p = star + 1; mark += 1; t = mark
            } else {
                return false
            }
        }
        while p < pattern.count, pattern[p] == "*" { p += 1 }
        return p == pattern.count
    }

    /// Lists folders once per look, and finds the files a pattern matches.
    struct Finder {
        let root: URL
        private var listings: [String: [(name: String, isDirectory: Bool)]] = [:]

        init(root: URL) { self.root = root }

        mutating func entries(_ dir: String) -> [(name: String, isDirectory: Bool)] {
            if let listed = listings[dir] { return listed }
            let url = dir.isEmpty ? root : root.appendingPathComponent(dir)
            let urls = (try? FileManager.default.contentsOfDirectory(at: url, includingPropertiesForKeys: [.isDirectoryKey])) ?? []
            let listed = urls.map { ($0.lastPathComponent, (try? $0.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true) }
                .sorted { $0.0 < $1.0 }
            listings[dir] = listed
            return listed
        }

        /// The files `pattern` (no `{}` left) matches, from the root.
        mutating func files(matching pattern: String) -> [String] {
            var dirs = [""]
            let segments = pattern.split(separator: "/").map(String.init)
            for (index, segment) in segments.enumerated() {
                let last = index == segments.count - 1
                var next: [String] = []
                for dir in dirs {
                    var hits = entries(dir).filter { entry in
                        entry.isDirectory != last && wildcard(segment, matches: entry.name)
                            && (segment.hasPrefix(".") || !entry.name.hasPrefix("."))
                            && (segment != "*" || !ProjectIcon.skipped.contains(entry.name.lowercased()))
                    }
                    if hits.count > 64 { hits = Array(hits.prefix(64)) }
                    next += hits.map { dir + $0.name + (last ? "" : "/") }
                }
                dirs = next
                if dirs.isEmpty { break }
            }
            return dirs
        }
    }

    // MARK: The picture

    /// The repository's icon, drawn at most `pixels` on a side (so a 1024-pixel app icon costs what a small one does).
    static func thumbnail(in root: URL, pixels: Int = ProjectIcon.pixels) -> CGImage? {
        for candidate in candidates(in: root) {
            if let image = thumbnail(of: root.appendingPathComponent(candidate.path), kind: candidate.kind, pixels: pixels) {
                return image
            }
        }
        return nil
    }

    static func thumbnail(of url: URL, kind: Kind, pixels: Int) -> CGImage? {
        if kind == .svg {
            // Not one ImageIO reads; NSImage draws it at the size asked for.
            guard let image = NSImage(contentsOf: url), image.size.width > 0, image.size.height > 0 else { return nil }
            let scale = CGFloat(pixels) / max(image.size.width, image.size.height)
            let (w, h) = (max(1, Int((image.size.width * scale).rounded())), max(1, Int((image.size.height * scale).rounded())))
            guard let context = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                                          space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
            let graphics = NSGraphicsContext(cgContext: context, flipped: false)
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = graphics
            image.draw(in: NSRect(x: 0, y: 0, width: w, height: h))
            NSGraphicsContext.restoreGraphicsState()
            return context.makeImage()
        }
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
        // An .ico or .icns holds several sizes: the largest makes the best small one.
        var best = 0, bestArea = -1
        for index in 0..<CGImageSourceGetCount(source) {
            let properties = CGImageSourceCopyPropertiesAtIndex(source, index, nil) as? [CFString: Any]
            let area = ((properties?[kCGImagePropertyPixelWidth] as? Int) ?? 0) * ((properties?[kCGImagePropertyPixelHeight] as? Int) ?? 0)
            if area > bestArea { (best, bestArea) = (index, area) }
        }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: pixels,
            kCGImageSourceCreateThumbnailWithTransform: true,
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, best, options as CFDictionary)
    }
}
