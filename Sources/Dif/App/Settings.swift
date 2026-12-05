import AppKit
import Observation

/// User preferences, persisted in UserDefaults.
@MainActor
@Observable
final class Settings {
    static let shared = Settings()

    static let uiFontRange: ClosedRange<Double> = 11...17
    static let terminalFontRange: ClosedRange<Double> = 9...24
    /// The sidebar holds the project list and the file tree, so it may grow wider than a plain source list.
    static let sidebarRange: ClosedRange<Double> = 200...480
    /// The commit message box, including its button row; dragged by the line above it.
    static let commitBoxRange: ClosedRange<Double> = 96...640
    static let foldContextRange: ClosedRange<Int> = 0...20

    enum Appearance: String, CaseIterable {
        case system, light, dark

        var title: String {
            switch self {
            case .system: return L("System", "跟随系统")
            case .light: return L("Light", "浅色")
            case .dark: return L("Dark", "深色")
            }
        }
    }

    /// The app's own defaults domain: its bundle identifier, or the executable's name for a bare build.
    nonisolated static let domain = Bundle.main.bundleIdentifier ?? ProcessInfo.processInfo.processName

    /// The interface language. It is kept where macOS keeps an app's own language, `AppleLanguages` in the app's
    /// defaults (System Settings ▸ General ▸ Language & Region ▸ Applications writes the same key), so what macOS
    /// and Sparkle draw follows it too. The interface reads it once, at launch: a change shows after a restart.
    enum Language: String, CaseIterable {
        case system, english, chinese

        static let key = "AppleLanguages"

        /// Language names are written in their own language, so people find theirs whatever the interface shows.
        var title: String {
            switch self {
            case .system: return L("System", "跟随系统")
            case .english: return "English"
            case .chinese: return "简体中文"
            }
        }

        /// What the app's `AppleLanguages` holds for this choice; nothing means the system's languages apply.
        var appleLanguages: [String]? {
            switch self {
            case .system: return nil
            case .english: return ["en"]
            case .chinese: return ["zh-Hans"]
            }
        }

        /// The choice an app's own `AppleLanguages` stands for. DiffCode shows English for every language but
        /// Chinese, so that is what the others count as.
        init(appleLanguages: [String]?) {
            guard let first = appleLanguages?.first else {
                self = .system
                return
            }
            self = first.hasPrefix("zh") ? .chinese : .english
        }

        /// Whether the interface is in Chinese with this choice, given the system's own languages.
        func isChinese(system: [String]) -> Bool {
            switch self {
            case .system: return system.first?.hasPrefix("zh") ?? false
            case .english: return false
            case .chinese: return true
            }
        }

        /// The choice saved in the app's own domain. Not `defaults.object(forKey:)`, which falls back to the
        /// system's list and would make following the system look like a choice.
        static func stored(in defaults: UserDefaults = .standard, domain: String = Settings.domain) -> Language {
            Language(appleLanguages: defaults.persistentDomain(forName: domain)?[key] as? [String])
        }

        func store(in defaults: UserDefaults = .standard) {
            if let languages = appleLanguages {
                defaults.set(languages, forKey: Self.key)
            } else {
                defaults.removeObject(forKey: Self.key)
            }
        }

        /// The system's languages, leaving out the app's own choice.
        static var systemLanguages: [String] {
            CFPreferencesCopyAppValue(key as CFString, kCFPreferencesAnyApplication) as? [String] ?? []
        }
    }

    var appearance: Appearance
    /// The colours the window is drawn in: a built-in scheme's key, or `custom:` and the name of a theme file in the themes
    /// folder (#26). `appearance` picks their light or dark side.
    var scheme: String
    /// The language chosen in Settings. What this launch shows is `Localization.isChinese`.
    var language: Language
    var fontSize: Double
    /// Size of interface text (lists, headers, popups). Everything in the chrome scales from this.
    var uiFontSize: Double
    var terminalFontSize: Double
    /// Font families picked for code and for terminals; nil is the default face (see `MonospaceFonts`).
    var codeFontFamily: String?
    var terminalFontFamily: String?
    var unified: Bool
    var ignoreWhitespace: Bool
    /// Soft-wrap long lines in the viewer instead of scrolling sideways.
    var wrapLines: Bool
    /// Fold unchanged code in the viewer, leaving `foldContext` lines around each change (#22).
    var foldUnchanged: Bool
    var foldContext: Int
    var flatList: Bool
    var sidebarWidth: Double
    var listWidth: Double
    var terminalHeight: Double
    /// The terminals sit under the diff only, so the sidebar and the Changes list run to the bottom of the window
    /// (#38); off, they run the full width of the window. On unless full width was picked.
    var terminalUnderDiff: Bool
    /// The terminals were on screen when DiffCode last quit, so they come back with it (#40).
    var terminalVisible: Bool
    var commitBoxHeight: Double
    /// How tall the projects may grow above the file tree, as the user dragged it; nil is automatic.
    var projectsHeight: Double?
    /// How tall the selected commit's details are under the Log's commits, as the user dragged them; nil is the
    /// usual height.
    var logDetailsHeight: Double?
    /// The most a commit's message may take of those details, as the user dragged the line under it; nil shares them
    /// out by itself.
    var logMessageHeight: Double?
    /// The Git graph dropdown over the whole window (its Maximize button).
    var gitGraphMaximized: Bool
    /// How wide the Git graph's branch list is, as the user dragged it; nil is the usual width.
    var gitGraphBranchesWidth: Double?
    /// How much of the side-by-side diff the left side takes, as the user dragged the line between them; nil is half.
    var diffSplit: Double?
    /// Keep the file tree's selection on whatever file the viewer is showing.
    var followFile: Bool
    /// The file tree lists files `.gitignore` leaves out as well (#24, #34).
    var showIgnoredFiles: Bool
    /// The Changes list is git's index, staged and unstaged, and Commit commits what is staged (#35); off, ticks
    /// pick what to commit and the index is left alone.
    var useStagingArea: Bool
    /// The editor F4 opens the file in, at the line; nil until one is chosen.
    var editor: ExternalEditor?
    /// The AI tool that writes commit messages and reviews commits (#35), a command line such as `claude -p`; nil
    /// until one is chosen.
    var aiCommand: String?

    @ObservationIgnored private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        // First launch is dark, as Android Studio's default theme is; a choice made in Settings is kept.
        appearance = Appearance(rawValue: defaults.string(forKey: "appearance") ?? "") ?? .dark
        scheme = defaults.string(forKey: "colorScheme").flatMap { $0.isEmpty ? nil : $0 } ?? "default"
        language = Language.stored(in: defaults)
        fontSize = defaults.object(forKey: "fontSize") as? Double ?? 12
        uiFontSize = min(Self.uiFontRange.upperBound, max(Self.uiFontRange.lowerBound, defaults.object(forKey: "uiFontSize") as? Double ?? 13))
        terminalFontSize = min(Self.terminalFontRange.upperBound,
                               max(Self.terminalFontRange.lowerBound, defaults.object(forKey: "terminalFontSize") as? Double ?? 12))
        codeFontFamily = defaults.string(forKey: "codeFontFamily").flatMap { $0.isEmpty ? nil : $0 }
        terminalFontFamily = defaults.string(forKey: "terminalFontFamily").flatMap { $0.isEmpty ? nil : $0 }
        unified = defaults.bool(forKey: "unified")
        ignoreWhitespace = defaults.bool(forKey: "ignoreWhitespace")
        wrapLines = defaults.bool(forKey: "wrapLines")
        foldUnchanged = defaults.bool(forKey: "foldUnchanged")
        foldContext = min(Self.foldContextRange.upperBound,
                          max(Self.foldContextRange.lowerBound, defaults.object(forKey: "foldContext") as? Int ?? 3))
        flatList = defaults.bool(forKey: "flatList")
        let sidebar = defaults.object(forKey: "sidebarWidth") as? Double ?? 240
        sidebarWidth = min(Self.sidebarRange.upperBound, max(Self.sidebarRange.lowerBound, sidebar))
        listWidth = defaults.object(forKey: "listWidth") as? Double ?? 300
        terminalHeight = defaults.object(forKey: "terminalHeight") as? Double ?? 280
        // Under a key of its own since under the diff became the default: every quit wrote "terminalUnderDiff", so
        // its false does not tell a choice from the old default.
        terminalUnderDiff = defaults.string(forKey: "terminalPlacement") != "fullWidth"
        terminalVisible = defaults.bool(forKey: "terminalVisible")
        commitBoxHeight = min(Self.commitBoxRange.upperBound,
                              max(Self.commitBoxRange.lowerBound, defaults.object(forKey: "commitBoxHeight") as? Double ?? 140))
        followFile = defaults.object(forKey: "followFile") as? Bool ?? false
        showIgnoredFiles = defaults.bool(forKey: "showIgnoredFiles")
        useStagingArea = defaults.bool(forKey: "useStagingArea")
        projectsHeight = (defaults.object(forKey: "projectsHeight") as? Double).map { max(0, $0) }
        logDetailsHeight = (defaults.object(forKey: "logDetailsHeight") as? Double).map { max(0, $0) }
        logMessageHeight = (defaults.object(forKey: "logMessageHeight") as? Double).map { max(0, $0) }
        gitGraphMaximized = defaults.bool(forKey: "gitGraphMaximized")
        gitGraphBranchesWidth = (defaults.object(forKey: "gitGraphBranchesWidth") as? Double).map { max(0, $0) }
        diffSplit = (defaults.object(forKey: "diffSplit") as? Double).map { min(0.95, max(0.05, $0)) }
        if let command = defaults.string(forKey: "editorCommand"), !command.isEmpty {
            editor = ExternalEditor(name: defaults.string(forKey: "editorName") ?? "", command: command)
        }
        aiCommand = defaults.string(forKey: "aiCommand").flatMap { $0.isEmpty ? nil : $0 }
    }

    func save() {
        defaults.set(appearance.rawValue, forKey: "appearance")
        defaults.set(scheme, forKey: "colorScheme")
        defaults.set(fontSize, forKey: "fontSize")
        defaults.set(uiFontSize, forKey: "uiFontSize")
        defaults.set(terminalFontSize, forKey: "terminalFontSize")
        defaults.set(codeFontFamily, forKey: "codeFontFamily")  // nil removes the key
        defaults.set(terminalFontFamily, forKey: "terminalFontFamily")
        defaults.set(unified, forKey: "unified")
        defaults.set(ignoreWhitespace, forKey: "ignoreWhitespace")
        defaults.set(wrapLines, forKey: "wrapLines")
        defaults.set(foldUnchanged, forKey: "foldUnchanged")
        defaults.set(foldContext, forKey: "foldContext")
        defaults.set(flatList, forKey: "flatList")
        defaults.set(sidebarWidth, forKey: "sidebarWidth")
        defaults.set(listWidth, forKey: "listWidth")
        defaults.set(terminalHeight, forKey: "terminalHeight")
        defaults.set(terminalUnderDiff ? "underDiff" : "fullWidth", forKey: "terminalPlacement")
        defaults.removeObject(forKey: "terminalUnderDiff")  // the key before, see init
        defaults.set(terminalVisible, forKey: "terminalVisible")
        defaults.set(commitBoxHeight, forKey: "commitBoxHeight")
        defaults.set(followFile, forKey: "followFile")
        defaults.set(showIgnoredFiles, forKey: "showIgnoredFiles")
        defaults.set(useStagingArea, forKey: "useStagingArea")
        defaults.set(projectsHeight, forKey: "projectsHeight")  // nil removes the key
        defaults.set(logDetailsHeight, forKey: "logDetailsHeight")
        defaults.set(logMessageHeight, forKey: "logMessageHeight")  // nil removes the key
        defaults.set(gitGraphMaximized, forKey: "gitGraphMaximized")
        defaults.set(gitGraphBranchesWidth, forKey: "gitGraphBranchesWidth")  // nil removes the key
        defaults.set(diffSplit, forKey: "diffSplit")  // nil removes the key
        defaults.set(editor?.name, forKey: "editorName")
        defaults.set(editor?.command, forKey: "editorCommand")
        defaults.set(aiCommand, forKey: "aiCommand")  // nil removes the key
        // Not the language: it is written when chosen, so that quitting never puts back a stale one over a
        // choice made since in System Settings.
    }

    /// Saves a language picked in Settings; it shows from the next launch.
    func chooseLanguage(_ choice: Language) {
        language = choice
        choice.store(in: defaults)
    }

    /// Picks up a language set elsewhere since launch (System Settings ▸ Language & Region ▸ Applications).
    func reloadLanguage() {
        let stored = Language.stored(in: defaults)
        if stored != language { language = stored }
    }

    /// The chosen language is not the one this launch shows, so a restart is due.
    var languageNeedsRestart: Bool {
        language.isChinese(system: Language.systemLanguages) != Localization.isChinese
    }

    func applyAppearance() {
        switch appearance {
        case .system: NSApp.appearance = nil
        case .light: NSApp.appearance = NSAppearance(named: .aqua)
        case .dark: NSApp.appearance = NSAppearance(named: .darkAqua)
        }
    }

    /// Picks a colour scheme by its key and redraws with it: SwiftUI views follow by themselves, AppKit views that keep
    /// colours of their own hear `difSchemeChanged`. A theme file is read again even when it is the one in use.
    func chooseScheme(_ key: String) {
        if key != scheme {
            scheme = key
            save()
        }
        ThemeLibrary.shared.use(key)
    }
}
