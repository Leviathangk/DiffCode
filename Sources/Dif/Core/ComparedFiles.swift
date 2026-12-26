import Foundation

/// The two sides of Compare Files as typed, or named after `diffcode` in a terminal (#198): each a file on this Mac, or
/// one on another computer (#197), written as scp takes it: `me@server:/etc/nginx/nginx.conf`, `server:~/app.conf`,
/// `ssh://me@server:2222/etc/hosts`.
enum ComparedFiles {
    /// The file `text` names; nil when it is neither a whole path nor an address. A computer alone (`server:`) is one with
    /// no path yet, which `pair` takes from the other side.
    static func parse(_ text: String) -> URL? {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        // As Windows' "Copy as path" and some terminals write it.
        for quote in ["\"", "'"] where text.count > 2 && text.hasPrefix(quote) && text.hasSuffix(quote) { text = String(text.dropFirst().dropLast()) }
        if text.hasPrefix("/") || text == "~" || text.hasPrefix("~/") {
            return URL(fileURLWithPath: (text as NSString).expandingTildeInPath).standardizedFileURL
        }
        if text.lowercased().hasPrefix("file://") { return URL(string: text).flatMap { $0.isFileURL ? $0.standardizedFileURL : nil } }
        guard !AppEnvironment.isAppStore, !text.contains("://") || text.lowercased().hasPrefix("ssh://"),
              let place = SSHLocation(parsing: text) else { return nil }
        return place.url
    }

    /// Both sides. A computer alone stands for the file of the other side's path there: `web1:/etc/hosts` and `web2:`.
    static func pair(_ left: String, _ right: String) -> [URL]? {
        guard let left = parse(left), let right = parse(right) else { return nil }
        switch (namesNoFile(left), namesNoFile(right)) {
        case (false, false): return [left, right]
        case (true, false): return samePath(as: right, on: left).map { [$0, right] }
        case (false, true): return samePath(as: left, on: right).map { [left, $0] }
        case (true, true): return nil
        }
    }

    private static func namesNoFile(_ url: URL) -> Bool { SSHLocation(url).map { $0.fromHome && $0.path.isEmpty } ?? false }

    private static func samePath(as file: URL, on computer: URL) -> URL? {
        guard var place = SSHLocation(file), let target = computer.sshTarget else { return nil }
        place.target = target
        return place.url
    }

    /// Two files opened at once in Finder, which are compared as two named after `diffcode` are; nil for one file, for
    /// more, and with a folder among them. Finder does not tell which was meant to come first: by name, as it lists them.
    static func openedTogether(_ urls: [URL]) -> [URL]? {
        guard urls.count == 2, urls.allSatisfy({ url in
            var isDirectory: ObjCBool = false
            return url.isFileURL && FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory) && !isDirectory.boolValue
        }) else { return nil }
        return urls.sorted { $0.path.localizedStandardCompare($1.path) == .orderedAscending }
    }

    /// Why a side cannot be compared, as far as this Mac knows without asking another computer.
    static func problem(_ text: String) -> String? {
        guard let url = parse(text) else {
            return AppEnvironment.isAppStore ? L("Type the whole path, from /", "请填写完整路径（从 / 开始）")
                : L("Type a whole path, or a server's file: me@server:/etc/hosts", "请填写完整路径，或服务器上的文件：me@server:/etc/hosts")
        }
        guard url.isFileURL else { return nil }
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory) else { return L("There is no such file", "没有这个文件") }
        return isDirectory.boolValue ? L("That is a folder: use Compare Folders…", "这是文件夹，请用「比较文件夹…」") : nil
    }

    /// The file as it is typed and read by a person: `~/work/app.yml`, `me@server:/etc/hosts`.
    static func label(_ url: URL) -> String {
        guard let place = SSHLocation(url) else { return (url.path as NSString).abbreviatingWithTildeInPath }
        return place.fromHome ? (place.target.port == nil ? place.label : url.absoluteString) : url.displayPath
    }
}

extension SSHLocation {
    /// The place as DiffCode keeps it. What is in the home folder, whose path only the computer knows, is under `/~/`.
    var url: URL { .ssh(target, path: fromHome ? "/~/" + path : path) }

    init?(_ url: URL) {
        guard let target = url.sshTarget else { return nil }
        let path = url.remotePath
        if path == "/~" || path.hasPrefix("/~/") {
            self.init(target: target, path: String(path.dropFirst(3)), fromHome: true)
        } else {
            self.init(target: target, path: path, fromHome: false)
        }
    }
}
