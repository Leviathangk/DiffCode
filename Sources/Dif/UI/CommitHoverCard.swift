import AppKit
import SwiftUI

/// The card a commit's row shows when the pointer rests on it (#55): the whole message, who wrote it and when, and the
/// hash. The rows show only the first line, cut short. One small window that takes neither focus nor clicks, near the
/// pointer; the message's body is read on the first hover and kept.
@MainActor
final class CommitHoverCard {
    static let shared = CommitHoverCard()

    /// How long the pointer rests on a row before its card shows.
    static let delay: Duration = .milliseconds(500)

    private var panel: NSPanel?
    private var pending: Task<Void, Never>?
    /// The commit whose card shows, or will once the pointer has rested long enough.
    private(set) var current: String?
    /// The commit whose card a click or a key put away: it stays away until the pointer has been elsewhere.
    private var putAway: String?
    private var monitor: Any?
    private var resignObserver: NSObjectProtocol?
    /// Commits' whole messages, read on the first hover.
    private var messages: [String: String] = [:]

    /// The pointer came onto (`inside`) or left a commit's row; `dir` is the repository, to read the body from.
    /// `avatars` and `onGitHub` say how the author shows (#82).
    func hover(_ commit: Commit, in dir: URL?, inside: Bool, avatars: Settings.AuthorAvatars = .off, onGitHub: Bool = false) {
        guard inside else {
            if putAway == commit.hash { putAway = nil }
            if current == commit.hash { hide() }
            return
        }
        guard current != commit.hash, putAway != commit.hash else { return }
        hide()
        putAway = nil
        current = commit.hash
        watchForInput()
        pending = Task { [weak self] in
            try? await Task.sleep(for: Self.delay)
            guard !Task.isCancelled, let self, self.current == commit.hash else { return }
            var message = self.messages[commit.hash]
            if message == nil, let dir {
                message = await Git.commitBody(commit.hash, in: dir)
                if self.messages.count > 500 { self.messages.removeAll() }
                self.messages[commit.hash] = message
            }
            guard !Task.isCancelled, self.current == commit.hash else { return }
            self.show(commit, message: message ?? "", avatars: avatars, onGitHub: onGitHub)
        }
    }

    func hide() {
        pending?.cancel()
        pending = nil
        current = nil
        panel?.orderOut(nil)
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        if let resignObserver { NotificationCenter.default.removeObserver(resignObserver) }
        resignObserver = nil
    }

    #if DEBUG || DIF_HOOKS
    /// Whether the card shows now, for the debug hooks.
    var isShown: Bool { panel?.isVisible == true }
    var shownSize: CGSize { panel?.frame.size ?? .zero }

    /// The card as it shows, as a PNG, for the debug hooks (a window capture leaves it out).
    func snapshotPNG() -> Data? {
        guard let view = panel?.contentView, let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return nil }
        view.cacheDisplay(in: view.bounds, to: rep)
        return rep.representation(using: .png, properties: [:])
    }
    #endif

    private func show(_ commit: Commit, message: String, avatars: Settings.AuthorAvatars, onGitHub: Bool) {
        // The title is the message's first line, not git's subject: that is the whole first paragraph (#129).
        let (title, body) = CommitMessage.titleAndBody(of: message)
        let card = CommitCardView(commit: commit, title: title.isEmpty ? commit.subject : title, details: body, avatars: avatars, onGitHub: onGitHub)
        let host = NSHostingView(rootView: card)
        let size = host.fittingSize
        let panel = self.panel ?? Self.makePanel()
        self.panel = panel
        host.frame = CGRect(origin: .zero, size: size)
        panel.contentView = host

        // Below and right of the pointer, like a tooltip; above it when there is no room below.
        let mouse = NSEvent.mouseLocation
        let screen = NSScreen.screens.first { $0.frame.contains(mouse) } ?? NSScreen.main
        let room = screen?.visibleFrame ?? CGRect(x: 0, y: 0, width: 10_000, height: 10_000)
        var origin = CGPoint(x: mouse.x + 4, y: mouse.y - 22 - size.height)
        if origin.y < room.minY + 4 { origin.y = mouse.y + 14 }
        origin.x = min(max(room.minX + 4, origin.x), room.maxX - size.width - 4)
        origin.y = min(max(room.minY + 4, origin.y), room.maxY - size.height - 4)
        panel.setFrame(CGRect(origin: origin, size: size), display: true)
        panel.orderFront(nil)
    }

    /// The card goes at a click, a key, a scroll, or when the app is left. A click or a key does not wait for it to show
    /// either: a commit just picked shows elsewhere, and the card would come up over that.
    private func watchForInput() {
        if monitor == nil {
            monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown, .scrollWheel, .keyDown]) { [weak self] event in
                self?.input(event.type)
                return event
            }
        }
        if resignObserver == nil {
            resignObserver = NotificationCenter.default.addObserver(forName: NSApplication.didResignActiveNotification, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.hide() }
            }
        }
    }

    func input(_ type: NSEvent.EventType) {
        if type != .scrollWheel {
            let commit = current
            hide()
            putAway = commit
        } else if panel?.isVisible == true {
            hide()
        }
    }

    private static func makePanel() -> NSPanel {
        let panel = NSPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.ignoresMouseEvents = true
        panel.level = .popUpMenu
        panel.isReleasedWhenClosed = false
        panel.hidesOnDeactivate = true
        panel.collectionBehavior = [.transient, .ignoresCycle, .fullScreenAuxiliary]
        return panel
    }
}

/// What the card says; its message shows some Markdown (#129).
private struct CommitCardView: View {
    var commit: Commit
    /// The message's first line.
    var title: String
    /// The rest of the message, without the blank lines it starts with.
    var details: String
    var avatars = Settings.AuthorAvatars.off
    var onGitHub = false

    private static let relative: RelativeDateTimeFormatter = {
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .full
        return formatter
    }()

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            CommitMessageLabel(message: title.isEmpty ? commit.shortHash : title, size: 12.5 * UI.scale, weight: .semibold)
                .fixedSize(horizontal: false, vertical: true)
            if !details.isEmpty {
                // At most 24 lines of it.
                CommitMessageLabel(message: details, size: 12 * UI.scale, tone: .secondary, most: 24)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxHeight: UI.s(400), alignment: .top)
                    .clipped()
            }
            Rectangle().fill(Color.difHairline).frame(height: 1).padding(.vertical, 1)
            HStack(spacing: 5) {
                if avatars != .off {
                    AuthorAvatar(name: commit.author, email: commit.email, github: avatars == .github && onGitHub, size: 16)
                }
                Text(commit.email.isEmpty ? commit.author : "\(commit.author) <\(commit.email)>")
                    .font(.ui(size: 11))
                    .foregroundStyle(Color.difText2)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            HStack(spacing: 6) {
                Text(commit.date.formatted(date: .abbreviated, time: .shortened))
                Text("(" + Self.relative.localizedString(for: commit.date, relativeTo: Date()) + ")")
            }
            .font(.ui(size: 11))
            .foregroundStyle(Color.difText3)
            .lineLimit(1)
            Text(commit.hash)
                .font(.code(10.5))
                .foregroundStyle(Color.difAccent)
                .lineLimit(1)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(width: UI.s(420), alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color.difElevated))
        .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Color.difHairline, lineWidth: 1))
        .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
    }
}
