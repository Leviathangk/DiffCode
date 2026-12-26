import AppKit
import UniformTypeIdentifiers
import WebKit

/// Export as HTML and as PDF (#42). Both are the same page: the HTML `MarkdownHTML` writes, with the pictures in it,
/// code coloured, formulas as MathML; the PDF is that page printed by WebKit, so it breaks into pages as a browser
/// prints it.
enum MarkdownExportFormat {
    case html, pdf

    var fileExtension: String { self == .html ? "html" : "pdf" }
    var contentType: UTType { self == .html ? .html : .pdf }
}

extension ViewerModel {
    /// The shown Markdown file as it is now (what was typed and not yet saved included), read, with what finds its
    /// pictures and the file's name and folder. Nil when no Markdown file shows.
    func markdownForExport() -> (text: [UInt16], doc: MarkdownDocument, images: MarkdownImages, name: String, folder: URL?)? {
        guard markdownMode != nil, let doc = document, case .text = doc.content, let request else { return nil }
        let file = request.root.appendingPathComponent(request.path)
        let local = request.root.isFileURL && !request.root.isSSH
        let name = (request.path as NSString).lastPathComponent
        if let page = markdownView?.textView, markdownMode != .source, page.excerpt == nil {
            return (Array(page.source.utf16), page.document, page.images, name, local ? file.deletingLastPathComponent() : nil)
        }
        let text = Array(doc.right.lines.joined(separator: "\n").utf16)
        let images = MarkdownImages()
        if local {
            images.base = file.deletingLastPathComponent()
            images.root = request.root
        }
        if let hash = request.commitShown {
            images.revision = .init(commit: hash, folder: (request.path as NSString).deletingLastPathComponent, repository: request.root)
        }
        return (text, MarkdownDocument.parse(text), images, name, local ? file.deletingLastPathComponent() : nil)
    }
}

extension AppStore {
    func presentMarkdownExport(_ format: MarkdownExportFormat) {
        guard let shown = viewer.markdownForExport() else { return }
        let panel = NSSavePanel()
        panel.allowedContentTypes = [format.contentType]
        panel.canCreateDirectories = true
        panel.nameFieldStringValue = (shown.name as NSString).deletingPathExtension + "." + format.fileExtension
        if let folder = shown.folder { panel.directoryURL = folder }
        panel.prompt = L("Export", "导出")
        let done: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            if response == .OK, let url = panel.url { self?.exportMarkdown(format, to: url) }
        }
        if let window { panel.beginSheetModal(for: window, completionHandler: done) } else { done(panel.runModal()) }
    }

    func exportMarkdown(_ format: MarkdownExportFormat, to url: URL) {
        guard let shown = viewer.markdownForExport() else { return }
        let title = MarkdownHTML.title(shown.text, shown.doc, fallback: (shown.name as NSString).deletingPathExtension)
        let web = settings.markdownWebPictures
        let html = MarkdownExport.page(shown.text, shown.doc, title: title, images: shown.images, webPictures: web, forPrint: format == .pdf)
        let reveal = ToastAction(title: L("Reveal in Finder", "在 Finder 中显示")) { NSWorkspace.shared.activateFileViewerSelecting([url]) }
        let failed = L("Couldn't export \(url.lastPathComponent)", "无法导出 \(url.lastPathComponent)")
        switch format {
        case .html:
            do {
                try Data(html.utf8).write(to: url, options: .atomic)
                showToast(L("Exported \(url.lastPathComponent)", "已导出 \(url.lastPathComponent)"), action: reveal)
            } catch {
                showFailure(failed, error)
            }
        case .pdf:
            MarkdownPDF.write(html, to: url) { [weak self] error in
                if let error {
                    self?.showFailure(failed, error)
                } else {
                    self?.showToast(L("Exported \(url.lastPathComponent)", "已导出 \(url.lastPathComponent)"), action: reveal)
                }
            }
        }
    }
}

@MainActor
enum MarkdownExport {
    /// The page for a document: its pictures put in it as `data:` addresses (those on the web too, when they are
    /// fetched and have arrived), its code coloured. `forPrint`: the page loads nothing from anywhere, pictures on the
    /// web aside when `webPictures` lets them be fetched.
    static func page(_ text: [UInt16], _ doc: MarkdownDocument, title: String, images: MarkdownImages, webPictures: Bool,
                     forPrint: Bool) -> String {
        var parts = MarkdownHTML.Parts()
        parts.picture = { reference in
            if reference.lowercased().hasPrefix("data:") { return nil }
            guard let file = images.resolve(reference) else { return nil }
            return dataAddress(file)
        }
        parts.code = { language, code in colouredCode(language, code) }
        parts.math = { tex, display in try? MathML.string(tex, display: display) }
        parts.diagram = { source in MarkdownDiagram.svg(source) }
        var html = MarkdownHTML.page(text, doc, title: title, language: L("en", "zh-CN"), parts: parts)
        if forPrint {
            let pictures = webPictures ? "data: http: https:" : "data:"
            let policy = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src \(pictures); "
                + "style-src 'unsafe-inline'; font-src data:\">\n"
            if let head = html.range(of: "<meta charset=\"utf-8\">\n") { html.insert(contentsOf: policy, at: head.upperBound) }
        }
        return html
    }

    /// A file as a `data:` address, if it is not too large to put in a page.
    static func dataAddress(_ file: URL) -> String? {
        guard let size = try? file.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= MarkdownImages.maxBytes,
              let data = try? Data(contentsOf: file) else { return nil }
        let ext = file.pathExtension.lowercased()
        let type: String
        switch ext {
        case "svg": type = "image/svg+xml"
        case "jpg", "jpeg": type = "image/jpeg"
        case "": type = sniffedType(data)
        default: type = UTType(filenameExtension: ext)?.preferredMIMEType ?? sniffedType(data)
        }
        return "data:\(type);base64,\(data.base64EncodedString())"
    }

    /// What a picture is by its first bytes, for one read without a name (from the web, or a commit).
    private static func sniffedType(_ data: Data) -> String {
        let head = [UInt8](data.prefix(12))
        if head.starts(with: [0x89, 0x50, 0x4E, 0x47]) { return "image/png" }
        if head.starts(with: [0xFF, 0xD8, 0xFF]) { return "image/jpeg" }
        if head.starts(with: Array("GIF8".utf8)) { return "image/gif" }
        if head.count >= 12, head[0..<4] == [0x52, 0x49, 0x46, 0x46], head[8..<12] == [0x57, 0x45, 0x42, 0x50] { return "image/webp" }
        if let text = String(data: data.prefix(512), encoding: .utf8), text.contains("<svg") { return "image/svg+xml" }
        return "application/octet-stream"
    }

    /// Code in spans of the classes the page's look colours, as the editor colours it.
    static func colouredCode(_ language: String, _ code: String) -> String? {
        let spec = LanguageSpec.named(language)
        guard spec.family != .plain else { return nil }
        let lines = code.components(separatedBy: "\n")
        let spans = Highlighter.highlight(lines, language: spec)
        guard spans.contains(where: { !$0.isEmpty }) else { return nil }
        var out = ""
        for (index, line) in lines.enumerated() {
            if index > 0 { out += "\n" }
            let units = Array(line.utf16)
            var at = 0
            for span in index < spans.count ? spans[index] : [] {
                let start = min(Int(span.start), units.count), end = min(start + Int(span.length), units.count)
                guard start >= at, end > start else { continue }
                out += MarkdownHTML.escaped(String(decoding: units[at..<start], as: UTF16.self))
                let piece = MarkdownHTML.escaped(String(decoding: units[start..<end], as: UTF16.self))
                out += span.kind == .plain ? piece : "<span class=\"tok-\(span.kind.className)\">\(piece)</span>"
                at = end
            }
            out += MarkdownHTML.escaped(String(decoding: units[at...], as: UTF16.self))
        }
        return out
    }
}

private extension TokenKind {
    var className: String {
        switch self {
        case .plain: return "plain"
        case .keyword: return "keyword"
        case .string: return "string"
        case .comment: return "comment"
        case .number: return "number"
        case .annotation: return "annotation"
        case .function: return "function"
        case .constant: return "constant"
        case .tag: return "tag"
        case .attribute: return "attribute"
        }
    }
}

/// A page of HTML printed to a PDF file by WebKit, out of sight: on the paper the system uses (A4 or Letter), with
/// the margins a printed document has. Nothing on the page runs: no script, nothing loaded but what it holds.
@MainActor
final class MarkdownPDF: NSObject, WKNavigationDelegate {
    private static var running: Set<MarkdownPDF> = []
    private let web: WKWebView
    private let window: NSWindow
    private let url: URL
    private let completion: (Error?) -> Void

    struct Failure: LocalizedError {
        var errorDescription: String?
    }

    static func write(_ html: String, to url: URL, completion: @escaping (Error?) -> Void) {
        let printer = MarkdownPDF(url: url, completion: completion)
        running.insert(printer)
        printer.web.loadHTMLString(html, baseURL: nil)
    }

    private init(url: URL, completion: @escaping (Error?) -> Void) {
        self.url = url
        self.completion = completion
        let configuration = WKWebViewConfiguration()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        if #available(macOS 13.3, *) { configuration.preferences.shouldPrintBackgrounds = true }
        configuration.websiteDataStore = .nonPersistent()
        web = WKWebView(frame: NSRect(x: 0, y: 0, width: 800, height: 1000), configuration: configuration)
        web.appearance = NSAppearance(named: .aqua)
        // Never shown: printing wants the view in a window.
        window = NSWindow(contentRect: NSRect(x: -20000, y: -20000, width: 800, height: 1000), styleMask: [.borderless],
                          backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = web
        super.init()
        web.navigationDelegate = self
    }

    nonisolated func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        MainActor.assumeIsolated { print() }
    }

    nonisolated func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        MainActor.assumeIsolated { finish(error) }
    }

    nonisolated func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        MainActor.assumeIsolated { finish(error) }
    }

    private func print() {
        try? FileManager.default.removeItem(at: url)
        let info = NSPrintInfo(dictionary: [.jobDisposition: NSPrintInfo.JobDisposition.save, .jobSavingURL: url])
        info.paperSize = NSPrintInfo.shared.paperSize
        (info.topMargin, info.bottomMargin, info.leftMargin, info.rightMargin) = (50, 50, 54, 54)
        info.horizontalPagination = .fit
        info.verticalPagination = .automatic
        info.isHorizontallyCentered = false
        info.isVerticallyCentered = false
        let operation = web.printOperation(with: info)
        operation.showsPrintPanel = false
        operation.showsProgressPanel = false
        operation.view?.frame = web.bounds
        operation.runModal(for: window, delegate: self, didRun: #selector(printed(_:success:contextInfo:)), contextInfo: nil)
    }

    /// AppKit says the printing is done from a thread of its own.
    @objc nonisolated private func printed(_ operation: NSPrintOperation, success: Bool, contextInfo: UnsafeMutableRawPointer?) {
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                let written = success && FileManager.default.fileExists(atPath: self.url.path)
                self.finish(written ? nil : Failure(errorDescription: L("The page could not be printed.", "无法打印这个页面。")))
            }
        }
    }

    private func finish(_ error: Error?) {
        guard Self.running.contains(self) else { return }
        Self.running.remove(self)
        window.contentView = nil
        window.close()
        completion(error)
    }
}
