import AppKit
import SwiftUI

/// The name people see: menus, window title, About, messages. The code and the `dif` command keep the old
/// short name. The bundle identifier is `com.nanshanbei.DiffCode`; builds before 2026-11-13 were
/// `app.dif.viewer`, whose settings `LegacyDefaults` copies over once.
let appName = "DiffCode"

// MARK: - Localisation

enum Localization {
    /// The language this launch shows.
    private static let shown: Bool = Locale.preferredLanguages.first?.hasPrefix("zh") ?? false
    /// The one asked for with `speaking`, for what runs there and nothing else.
    @TaskLocal private static var asked: Bool?

    static var isChinese: Bool { asked ?? shown }

    /// What `make` makes with its texts in this language, whichever one the interface shows.
    static func speaking<T>(chinese: Bool, _ make: () throws -> T) rethrows -> T {
        try $asked.withValue(chinese, operation: make)
    }
}

/// Picks the English or Chinese string to match the system language.
func L(_ en: String, _ zh: String) -> String { Localization.isChinese ? zh : en }

// MARK: - Colours

extension NSColor {
    /// This colour laid over `under`, as one opaque colour: a see-through selection over the list it is drawn on.
    func over(_ under: NSColor) -> NSColor {
        guard let top = usingColorSpace(.sRGB), let bottom = under.usingColorSpace(.sRGB) else { return self }
        let a = top.alphaComponent
        func mix(_ t: CGFloat, _ b: CGFloat) -> CGFloat { t * a + b * (1 - a) }
        return NSColor(srgbRed: mix(top.redComponent, bottom.redComponent), green: mix(top.greenComponent, bottom.greenComponent),
                       blue: mix(top.blueComponent, bottom.blueComponent), alpha: 1)
    }

    convenience init(hex: UInt32, alpha: CGFloat = 1) {
        self.init(srgbRed: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255,
                  blue: CGFloat(hex & 0xFF) / 255, alpha: alpha)
    }

    /// `0xRRGGBBAA`, as theme files give colours.
    convenience init(rgba: UInt32) {
        self.init(hex: rgba >> 8, alpha: CGFloat(rgba & 0xFF) / 255)
    }

    static func dynamic(light: NSColor, dark: NSColor) -> NSColor {
        NSColor(name: nil) { appearance in
            appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark : light
        }
    }
}

extension Notification.Name {
    /// The colours changed: Settings picked another colour scheme, or the theme file in use was edited (#26). SwiftUI
    /// views follow by themselves (they read the colours through `Palette`); AppKit views that keep colours of their own
    /// listen for this.
    static let difSchemeChanged = Notification.Name("DifSchemeChanged")
}

/// The chrome colours of one scheme, each resolved automatically for light and dark appearance.
struct ChromeColors {
    let window: NSColor
    let sidebar: NSColor
    let panel: NSColor
    let elevated: NSColor
    let border: NSColor
    let hairline: NSColor
    let textPrimary: NSColor
    let textSecondary: NSColor
    let textTertiary: NSColor
    let accent: NSColor
    /// Text and icons on `accent`: white in DiffCode's own scheme, dark on Dracula's light purple.
    let onAccent: NSColor
    let hover: NSColor
    let selection: NSColor
    let chip: NSColor
    /// The caution icon of a question that asks before going ahead.
    let warning: NSColor
    let added: NSColor
    let removed: NSColor
    // A file's change, in lists and the file tree (added files use `added`).
    let modified: NSColor
    let deleted: NSColor
    let renamed: NSColor
    let untracked: NSColor
    let conflicted: NSColor
    /// Files Git ignores, in the file tree.
    let ignored: NSColor
    /// The commit graph's lanes.
    let lanes: [NSColor]

    /// Both sides of `spec`, one dynamic colour per slot.
    init(_ spec: ThemeSpec) {
        func color(_ slot: ThemeSlot) -> NSColor {
            .dynamic(light: NSColor(rgba: spec.light[slot]), dark: NSColor(rgba: spec.dark[slot]))
        }
        window = color(.window)
        sidebar = color(.sidebar)
        panel = color(.panel)
        elevated = color(.elevated)
        border = color(.border)
        hairline = color(.hairline)
        textPrimary = color(.text)
        textSecondary = color(.textSecondary)
        textTertiary = color(.textTertiary)
        accent = color(.accent)
        onAccent = color(.onAccent)
        hover = color(.hover)
        selection = color(.selection)
        chip = color(.chip)
        warning = color(.warning)
        added = color(.gitAdded)
        removed = color(.gitRemoved)
        modified = color(.gitModified)
        deleted = color(.gitDeleted)
        renamed = color(.gitRenamed)
        untracked = color(.gitUntracked)
        conflicted = color(.gitConflicted)
        ignored = color(.gitIgnored)
        lanes = ThemeSlot.lanes.map(color)
    }

    func status(_ kind: FileChange.Kind?) -> NSColor {
        switch kind {
        case .modified: return modified
        case .added: return added
        case .deleted: return deleted
        case .renamed: return renamed
        case .untracked: return untracked
        case .conflicted: return conflicted
        case nil: return textPrimary
        }
    }
}

/// Chrome colours of the scheme Settings picked, resolved automatically for light and dark appearance.
enum Palette {
    /// The picked scheme's colours. Read in a SwiftUI view's body, it redraws the view when they change.
    @MainActor static var current: ChromeColors { ThemeLibrary.shared.chrome }

    @MainActor static var window: NSColor { current.window }
    @MainActor static var sidebar: NSColor { current.sidebar }
    @MainActor static var panel: NSColor { current.panel }
    @MainActor static var elevated: NSColor { current.elevated }
    @MainActor static var border: NSColor { current.border }
    @MainActor static var hairline: NSColor { current.hairline }
    @MainActor static var textPrimary: NSColor { current.textPrimary }
    @MainActor static var textSecondary: NSColor { current.textSecondary }
    @MainActor static var textTertiary: NSColor { current.textTertiary }
    @MainActor static var accent: NSColor { current.accent }
    @MainActor static var onAccent: NSColor { current.onAccent }
    @MainActor static var hover: NSColor { current.hover }
    @MainActor static var selection: NSColor { current.selection }
    @MainActor static var chip: NSColor { current.chip }
    @MainActor static var warning: NSColor { current.warning }
    @MainActor static var added: NSColor { current.added }
    @MainActor static var removed: NSColor { current.removed }
    @MainActor static var ignored: NSColor { current.ignored }
    @MainActor static func status(_ kind: FileChange.Kind?) -> NSColor { current.status(kind) }
}

/// The NSColors behind these are made once per scheme: a view drawn again with the same scheme gets equal colours, and
/// with another scheme different ones, which is what redraws it.
extension Color {
    init(_ ns: NSColor) { self.init(nsColor: ns) }
    @MainActor static var difWindow: Color { Color(Palette.window) }
    @MainActor static var difSidebar: Color { Color(Palette.sidebar) }
    @MainActor static var difPanel: Color { Color(Palette.panel) }
    @MainActor static var difElevated: Color { Color(Palette.elevated) }
    @MainActor static var difBorder: Color { Color(Palette.border) }
    @MainActor static var difHairline: Color { Color(Palette.hairline) }
    @MainActor static var difText: Color { Color(Palette.textPrimary) }
    @MainActor static var difText2: Color { Color(Palette.textSecondary) }
    @MainActor static var difText3: Color { Color(Palette.textTertiary) }
    @MainActor static var difAccent: Color { Color(Palette.accent) }
    @MainActor static var difOnAccent: Color { Color(Palette.onAccent) }
    @MainActor static var difHover: Color { Color(Palette.hover) }
    @MainActor static var difSelection: Color { Color(Palette.selection) }
    @MainActor static var difChip: Color { Color(Palette.chip) }
    @MainActor static var difWarning: Color { Color(Palette.warning) }
    @MainActor static var difAdded: Color { Color(Palette.added) }
    @MainActor static var difRemoved: Color { Color(Palette.removed) }
    @MainActor static var difIgnored: Color { Color(Palette.ignored) }
    @MainActor static func status(_ kind: FileChange.Kind?) -> Color { Color(Palette.status(kind)) }
}

// MARK: - Code canvas theme

/// Pre-resolved CGColors for the code canvas, so drawing never touches dynamic colour lookup.
struct CanvasTheme {
    /// What `ThemeLibrary.revision` was when these colours were taken: a canvas whose theme has another one makes it
    /// again.
    let revision: Int
    let isDark: Bool
    let background: CGColor
    let text: CGColor
    let gutterText: CGColor
    let gutterTextStrong: CGColor
    /// In `TokenKind` order: plain, keyword, string, comment, number, annotation, function, constant, tag, attribute.
    let syntax: [CGColor]
    // Side-by-side follows the IntelliJ convention: blue = modified, green = inserted, grey = deleted.
    let modified: CGColor, modifiedWord: CGColor, modifiedMark: CGColor
    let added: CGColor, addedWord: CGColor, addedMark: CGColor
    let deleted: CGColor, deletedWord: CGColor, deletedMark: CGColor
    // Unified view uses the universal red/green.
    let removedLine: CGColor, removedWord: CGColor, removedMark: CGColor
    /// What git could not merge, in three panes (#178).
    let conflict: CGColor
    let selection: CGColor
    let searchMatch: CGColor
    let searchCurrent: CGColor
    let focusLine: CGColor
    let separator: CGColor
    let rulerThumb: CGColor
    let accent: CGColor
    /// Text and icons on `accent` (a gutter button under the pointer).
    let onAccent: CGColor

    /// One side of a scheme. The code sits on the window's colour, plain code in the editor's text colour.
    init(_ colors: ThemeColors, dark: Bool, revision: Int) {
        func c(_ slot: ThemeSlot) -> CGColor { NSColor(rgba: colors[slot]).cgColor }
        self.revision = revision
        isDark = dark
        background = c(.window)
        text = c(.editorText)
        gutterText = c(.lineNumber)
        gutterTextStrong = c(.gutterIcon)
        syntax = [ThemeSlot.editorText, .keyword, .string, .comment, .number, .annotation, .function, .constant, .tag, .attribute].map(c)
        modified = c(.modifiedLine)
        modifiedWord = c(.modifiedWord)
        modifiedMark = c(.modifiedMark)
        added = c(.addedLine)
        addedWord = c(.addedWord)
        addedMark = c(.addedMark)
        deleted = c(.deletedLine)
        deletedWord = c(.deletedWord)
        deletedMark = c(.deletedMark)
        removedLine = c(.removedLine)
        removedWord = c(.removedWord)
        removedMark = c(.removedMark)
        conflict = c(.gitConflicted)
        selection = c(.editorSelection)
        searchMatch = c(.searchMatch)
        searchCurrent = c(.searchCurrent)
        focusLine = c(.currentLine)
        separator = c(.separator)
        rulerThumb = c(.rulerThumb)
        accent = c(.accent)
        onAccent = c(.onAccent)
    }

    /// DiffCode's own dark side, until a canvas is shown and takes the colours of the scheme in use.
    static let placeholder = CanvasTheme(BuiltinThemes.standard.dark, dark: true, revision: -1)

    func line(_ kind: Hunk.Kind) -> CGColor {
        switch kind {
        case .modified: return modified
        case .added: return added
        case .deleted: return deleted
        }
    }

    /// The changes of three panes (#178): what is left to do in the colour of a conflict, what was a conflict in grey, and
    /// what git merged by itself as in any comparison, but paler.
    func line(_ look: ThreeWayText.Look) -> CGColor {
        switch look {
        case .modified: return Self.paler(modified)
        case .added: return Self.paler(added)
        case .deleted: return Self.paler(deleted)
        case .conflict: return Self.with(conflict, isDark ? 0.22 : 0.15)
        case .settled: return Self.with(text, isDark ? 0.08 : 0.06)
        }
    }

    func word(_ look: ThreeWayText.Look) -> CGColor {
        switch look {
        case .modified: return Self.paler(modifiedWord)
        case .added: return Self.paler(addedWord)
        case .deleted: return Self.paler(deletedWord)
        case .conflict: return Self.with(conflict, isDark ? 0.34 : 0.24)
        case .settled: return Self.with(text, isDark ? 0.13 : 0.1)
        }
    }

    func mark(_ look: ThreeWayText.Look) -> CGColor {
        switch look {
        case .modified: return Self.paler(modifiedMark)
        case .added: return Self.paler(addedMark)
        case .deleted: return Self.paler(deletedMark)
        case .conflict: return Self.with(conflict, 0.9)
        case .settled: return Self.with(text, 0.35)
        }
    }

    private static func with(_ color: CGColor, _ alpha: CGFloat) -> CGColor { color.copy(alpha: alpha) ?? color }
    private static func paler(_ color: CGColor) -> CGColor { with(color, color.alpha * 0.6) }

    func word(_ kind: Hunk.Kind) -> CGColor {
        switch kind {
        case .modified: return modifiedWord
        case .added: return addedWord
        case .deleted: return deletedWord
        }
    }

    func mark(_ kind: Hunk.Kind) -> CGColor {
        switch kind {
        case .modified: return modifiedMark
        case .added: return addedMark
        case .deleted: return deletedMark
        }
    }
}

/// The monospace faces code and terminals are drawn in: a family picked in Settings, else JetBrains Mono when it is
/// installed, else the system's own monospace face. A picked family that is no longer installed counts as none.
enum MonospaceFonts {
    /// What "Default" stands for in Settings.
    static var defaultName: String {
        NSFont(name: "JetBrainsMono-Regular", size: 12) != nil ? "JetBrains Mono" : "SF Mono"
    }

    static func font(family: String?, size: CGFloat) -> NSFont {
        if let family, let font = regular(family, size: size) { return font }
        return NSFont(name: "JetBrainsMono-Regular", size: size)
            ?? NSFont(name: "JetBrains Mono", size: size)
            ?? NSFont.monospacedSystemFont(ofSize: size, weight: .regular)
    }

    /// The regular face of an installed family; nil when no family has that name.
    static func regular(_ family: String, size: CGFloat) -> NSFont? {
        guard let font = NSFont(descriptor: NSFontDescriptor(fontAttributes: [.family: family]), size: size),
              font.familyName == family else { return nil }
        return font
    }

    /// The installed families code can be drawn in, by name: those whose letters, digits and punctuation all have
    /// one width (the canvas puts characters in columns). Tens of milliseconds, so not on the main thread.
    static func installed() -> [String] {
        let families = CTFontManagerCopyAvailableFontFamilyNames() as? [String] ?? []
        return families
            .filter { !$0.hasPrefix(".") && (regular($0, size: 12).map(isMonospaced) ?? false) }
            .sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    }

    /// Measured rather than read from the font's flags: some faces flagged monospace have Latin letters of
    /// different widths, and patched faces (Nerd Fonts) may lose the flag although their letters keep one width.
    static func isMonospaced(_ font: NSFont) -> Bool {
        let characters = Array("iMW0.l_m ".utf16)
        var glyphs = [CGGlyph](repeating: 0, count: characters.count)
        guard CTFontGetGlyphsForCharacters(font, characters, &glyphs, characters.count) else { return false }
        var advances = [CGSize](repeating: .zero, count: glyphs.count)
        CTFontGetAdvancesForGlyphs(font, .horizontal, glyphs, &advances, glyphs.count)
        let width = advances[0].width
        return width > 0 && advances.allSatisfy { abs($0.width - width) < 0.01 }
    }
}

/// Font and derived metrics for code rendering.
struct CodeFont: Equatable {
    let font: NSFont
    let size: CGFloat
    let lineHeight: CGFloat
    let baseline: CGFloat
    let charWidth: CGFloat

    /// `family`: a family picked in Settings, or nil for the default face.
    init(size: CGFloat, family: String? = nil) {
        self.size = size
        font = MonospaceFonts.font(family: family, size: size)
        lineHeight = (size * 1.5).rounded()
        let ascent = CTFontGetAscent(font), descent = CTFontGetDescent(font)
        baseline = ((lineHeight - (ascent + descent)) / 2 + ascent).rounded()
        charWidth = ("0" as NSString).size(withAttributes: [.font: font]).width
    }

    /// The code font Settings asks for.
    @MainActor
    static func current(_ settings: Settings = .shared) -> CodeFont {
        CodeFont(size: settings.fontSize, family: settings.codeFontFamily)
    }

    static func == (a: CodeFont, b: CodeFont) -> Bool { a.size == b.size && a.font.fontName == b.font.fontName }
}

/// Interface metrics. Sizes in the views are written for the default 13 pt interface font and
/// scaled from there, so one setting resizes every list, header and popup together.
///
/// The scale is read from the observable settings, so any view body that asks for a font or a
/// metric is re-evaluated automatically when the setting changes.
@MainActor
enum UI {
    static let baseFontSize: CGFloat = 13

    static var scale: CGFloat { CGFloat(Settings.shared.uiFontSize) / baseFontSize }

    /// A length that should grow with the interface font (row heights, icon boxes), in whole points.
    static func s(_ value: CGFloat) -> CGFloat { (value * scale).rounded() }
}

extension Font {
    /// Interface text. `size` is the size at the default interface font size.
    @MainActor
    static func ui(size: CGFloat, weight: Font.Weight = .regular, design: Font.Design = .default) -> Font {
        .system(size: size * UI.scale, weight: weight, design: design)
    }

    /// The UI's monospace face, matching the code canvas.
    @MainActor
    static func code(_ size: CGFloat, weight: Font.Weight = .regular) -> Font {
        let scaled = size * UI.scale
        if let family = Settings.shared.codeFontFamily, let font = MonospaceFonts.regular(family, size: scaled) {
            return .custom(font.fontName, size: scaled).weight(weight)
        }
        if NSFont(name: "JetBrainsMono-Regular", size: scaled) != nil {
            return .custom("JetBrains Mono", size: scaled).weight(weight)
        }
        return .system(size: scaled, weight: weight, design: .monospaced)
    }
}
