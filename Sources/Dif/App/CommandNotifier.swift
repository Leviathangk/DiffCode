import AppKit
import Observation
@preconcurrency import UserNotifications

/// Follows what runs in the foreground of a terminal, from readings taken now and then, and says when a command that ran
/// for a while has finished with nobody looking (#134).
struct CommandWatch {
    /// A command shorter than this is not worth a notification.
    static let least: TimeInterval = 10
    /// The shell has to have been back this long: between two commands of one line it is so for a moment.
    static let settled: TimeInterval = 1

    struct Finished: Equatable {
        /// The program that ran the longest of what the command ran.
        var name: String
        var startedAt: TimeInterval
        var seconds: TimeInterval
    }

    private var startedAt: TimeInterval?
    private var current = "", currentSince: TimeInterval = 0
    private var longest = "", longestTime: TimeInterval = -1
    /// When the shell was first seen back, and whether DiffCode was in front then.
    private var back: (at: TimeInterval, inFront: Bool)?

    /// A command is running, or has only just finished.
    var isOpen: Bool { startedAt != nil }

    /// A reading of the foreground: the program there, or nil while it is the shell. What comes back is a command that
    /// is worth telling about, once.
    mutating func read(running name: String?, inFront: Bool, at time: TimeInterval) -> Finished? {
        if let name {
            back = nil
            if startedAt == nil { (startedAt, current, currentSince) = (time, name, time) }
            if name != current {
                keepLongest(until: time)
                (current, currentSince) = (name, time)
            }
            return nil
        }
        guard startedAt != nil else { return nil }
        guard let back else {
            keepLongest(until: time)
            self.back = (time, inFront)
            return nil
        }
        guard time - back.at >= Self.settled else { return nil }
        return finish(at: back.at, seen: back.inFront || inFront)
    }

    /// The terminal ended by itself: with it, what ran there.
    mutating func ended(inFront: Bool, at time: TimeInterval) -> Finished? {
        guard startedAt != nil else { return nil }
        if back == nil { keepLongest(until: time) }
        return finish(at: back?.at ?? time, seen: inFront || back?.inFront == true)
    }

    private mutating func keepLongest(until time: TimeInterval) {
        guard time - currentSince > longestTime else { return }
        (longest, longestTime) = (current, time - currentSince)
    }

    private mutating func finish(at end: TimeInterval, seen: Bool) -> Finished? {
        defer { self = CommandWatch() }
        guard let startedAt, !seen, end - startedAt >= Self.least else { return nil }
        return Finished(name: longest, startedAt: startedAt, seconds: end - startedAt)
    }

    /// How long it took, as people say it.
    static func duration(_ seconds: TimeInterval) -> String {
        let total = Int(seconds.rounded()), hours = total / 3600, minutes = total % 3600 / 60, rest = total % 60
        if hours > 0 { return minutes == 0 ? L("\(hours) h", "\(hours) 小时") : L("\(hours) h \(minutes) min", "\(hours) 小时 \(minutes) 分") }
        if minutes > 0 { return rest == 0 ? L("\(minutes) min", "\(minutes) 分钟") : L("\(minutes) min \(rest) s", "\(minutes) 分 \(rest) 秒") }
        return L("\(rest) s", "\(rest) 秒")
    }
}

/// The system notifications of terminals nobody looks at: a command finished (#134), a program calls (#190).
@MainActor
@Observable
final class CommandNotifier: NSObject {
    static let shared = CommandNotifier()

    struct Note: Equatable {
        var title: String
        var body: String
        var session: UUID
        var project: UUID?
    }

    /// The user (or an administrator) does not let DiffCode notify: Settings says so by the switch.
    var isRefused = false
    /// A notification was clicked: the terminal it was about, and that one's project.
    @ObservationIgnored var onClick: ((_ session: UUID, _ project: UUID?) -> Void)?
    /// In tests, what takes the notes in the system's place.
    @ObservationIgnored var deliver: ((Note) -> Void)?
    @ObservationIgnored private var isStarted = false

    /// The system's own; it has none for a program that is not an app (tests, `swift run`), and asking for it there ends
    /// the program.
    private var center: UNUserNotificationCenter? {
        guard Bundle.main.bundleURL.pathExtension == "app", Bundle.main.bundleIdentifier != nil else { return nil }
        return .current()
    }

    /// Ready to post, and to hear of clicks. Asks nothing.
    func start() {
        guard !isStarted, let center else { return }
        isStarted = true
        center.delegate = self
        refresh()
    }

    /// The switch was turned on: the system asks the user, the first time.
    func ask() {
        guard let center else { return }
        start()
        center.requestAuthorization(options: [.alert, .sound]) { _, _ in
            DispatchQueue.main.async { MainActor.assumeIsolated { self.refresh() } }
        }
    }

    /// Whether notifications are let through: it can change in System Settings at any time.
    func refresh() {
        guard isStarted, let center else { return }
        center.getNotificationSettings { settings in
            let refused = settings.authorizationStatus == .denied
            DispatchQueue.main.async { MainActor.assumeIsolated { if self.isRefused != refused { self.isRefused = refused } } }
        }
    }

    func post(_ note: Note) {
        if let deliver { return deliver(note) }
        start()
        guard let center else { return }
        let content = UNMutableNotificationContent()
        content.title = note.title
        content.body = note.body
        content.sound = .default
        content.userInfo = ["session": note.session.uuidString, "project": note.project?.uuidString ?? ""]
        // One for each terminal: a later one takes the place of the one before.
        let request = UNNotificationRequest(identifier: note.session.uuidString, content: content, trigger: nil)
        // The system asks at most once; a question left unanswered when the switch was turned on comes again here.
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            if granted { UNUserNotificationCenter.current().add(request) }
        }
    }

    /// DiffCode is in front again, or goes: what they told is there to see, or gone.
    func clear() {
        guard isStarted, let center else { return }
        center.removeAllDeliveredNotifications()
    }

    /// The terminal of one is looked at.
    func clear(_ session: UUID) {
        guard isStarted, let center else { return }
        center.removeDeliveredNotifications(withIdentifiers: [session.uuidString])
    }

    /// Where notifications are allowed again.
    static func openSystemSettings() {
        let id = Bundle.main.bundleIdentifier ?? ""
        guard let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=\(id)") else { return }
        NSWorkspace.shared.open(url)
    }
}

extension CommandNotifier: UNUserNotificationCenterDelegate {
    /// With DiffCode in front the system would keep it to itself; the terminal it is about is not the one on screen.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                            withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .list, .sound])
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                            withCompletionHandler completionHandler: @escaping () -> Void) {
        let info = response.notification.request.content.userInfo
        let session = (info["session"] as? String).flatMap(UUID.init), project = (info["project"] as? String).flatMap(UUID.init)
        let clicked = response.actionIdentifier == UNNotificationDefaultActionIdentifier
        if clicked, let session {
            DispatchQueue.main.async { MainActor.assumeIsolated { self.onClick?(session, project) } }
        }
        completionHandler()
    }
}
