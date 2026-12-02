import AppKit
import SwiftUI

/// The name people see: menus, window title, About, messages. The code and the `dif` command keep the old
/// short name. The bundle identifier is `com.nanshanbei.DiffCode`; builds before 2026-11-13 were
/// `app.dif.viewer`, whose settings `LegacyDefaults` copies over once.
let appName = "DiffCode"

// MARK: - Localisation

enum Localization {
    static let isChinese: Bool = Locale.preferredLanguages.first?.hasPrefix("zh") ?? false
}

/// Picks the English or Chinese string to match the system language.
func L(_ en: String, _ zh: String) -> String { Localization.isChinese ? zh : en }

// MARK: - Colours

extension NSColor {
    convenience init(hex: UInt32, alpha: CGFloat = 1) {
        self.init(srgbRed: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255,
                  blue: CGFloat(hex & 0xFF) / 255, alpha: alpha)
    }

    static func dynamic(light: NSColor, dark: NSColor) -> NSColor {
        NSColor(name: nil) { appearance in
            appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark : light
        }
    }

    static func dyn(_ light: UInt32, _ dark: UInt32, lightAlpha: CGFloat = 1, darkAlpha: CGFloat = 1) -> NSColor {
        dynamic(light: NSColor(hex: light, alpha: lightAlpha), dark: NSColor(hex: dark, alpha: darkAlpha))
    }
}

/// The colours the whole window is drawn in: DiffCode's own, or Ethan Schoonover's Solarized. Each has a light and a
/// dark side; Settings ▸ Appearance picks which one shows.
enum Scheme: String, CaseIterable, Sendable {
    case standard = "default"
    case solarized

    var title: String {
        switch self {
        case .standard: return L("Default", "默认")
        case .solarized: return "Solarized"
        }
    }
}

extension Notification.Name {
    /// Settings picked another colour scheme. SwiftUI views follow by themselves (they read it through `Palette`);
    /// AppKit views that keep colours of their own listen for this.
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
    let hover: NSColor
    let selection: NSColor
    let chip: NSColor
    let added: NSColor
    let removed: NSColor
    // A file's change, in lists and the file tree (added files use `added`).
    let modified: NSColor
    let deleted: NSColor
    let renamed: NSColor
    let untracked: NSColor
    let conflicted: NSColor
    /// The commit graph's lanes, the same in light and dark.
    let lanes: [NSColor]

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
    static let standard = ChromeColors(
        window: .dyn(0xFFFFFF, 0x1E1F22),
        sidebar: .dyn(0xF0F1F4, 0x232428),
        panel: .dyn(0xF7F8FA, 0x2B2D30),
        elevated: .dyn(0xFFFFFF, 0x2F3136),
        border: .dyn(0xE1E3E8, 0x14151A),
        hairline: .dyn(0xEBECF0, 0x393B40),
        textPrimary: .dyn(0x1F2329, 0xDFE1E5),
        textSecondary: .dyn(0x6C707E, 0x9DA0A8),
        textTertiary: .dyn(0xA2A6B3, 0x868A91),
        accent: .dyn(0x3574F0, 0x548AF7),
        hover: .dyn(0x000000, 0xFFFFFF, lightAlpha: 0.05, darkAlpha: 0.06),
        selection: .dyn(0x3574F0, 0x548AF7, lightAlpha: 0.16, darkAlpha: 0.28),
        chip: .dyn(0x000000, 0xFFFFFF, lightAlpha: 0.06, darkAlpha: 0.09),
        added: .dyn(0x1E8A34, 0x73BD79),
        removed: .dyn(0xC7392F, 0xE5736B),
        modified: .dyn(0x1F5FD0, 0x6CA6F5),
        deleted: .dyn(0x7A7E87, 0x8C9199),
        renamed: .dyn(0x17858A, 0x4EC9B0),
        untracked: .dyn(0xB3402E, 0xE0766B),
        conflicted: .dyn(0xD12F2F, 0xF26C6C),
        lanes: [0x5C92F7, 0x57B46F, 0xE5A04B, 0xB57BEE, 0xEF6F8E, 0x3DBFC6, 0xD9B43B, 0xE5736B].map { NSColor(hex: $0) }
    )

    /// Solarized: base3/base2 backgrounds and base02/base00/base1 text in light, base03/base02 and base2/base1/base00
    /// in dark, the eight accents for everything that has a colour.
    static let solarized = ChromeColors(
        window: .dyn(0xFDF6E3, 0x002B36),
        sidebar: .dyn(0xEEE8D5, 0x03303B),
        panel: .dyn(0xF5EFDC, 0x073642),
        elevated: .dyn(0xFDF6E3, 0x0A3A46),
        border: .dyn(0xDDD6C1, 0x00212B),
        hairline: .dyn(0xE6DFCB, 0x1C454F),
        textPrimary: .dyn(0x073642, 0xEEE8D5),
        textSecondary: .dyn(0x657B83, 0x93A1A1),
        textTertiary: .dyn(0x93A1A1, 0x657B83),
        accent: .dyn(0x268BD2, 0x268BD2),
        hover: .dyn(0x586E75, 0x93A1A1, lightAlpha: 0.08, darkAlpha: 0.08),
        selection: .dyn(0x268BD2, 0x268BD2, lightAlpha: 0.18, darkAlpha: 0.30),
        chip: .dyn(0x586E75, 0x93A1A1, lightAlpha: 0.10, darkAlpha: 0.12),
        added: .dyn(0x859900, 0x859900),
        removed: .dyn(0xDC322F, 0xDC322F),
        modified: .dyn(0x268BD2, 0x268BD2),
        deleted: .dyn(0x839496, 0x839496),
        renamed: .dyn(0x2AA198, 0x2AA198),
        untracked: .dyn(0xCB4B16, 0xCB4B16),
        conflicted: .dyn(0xDC322F, 0xDC322F),
        lanes: [0x268BD2, 0x859900, 0xCB4B16, 0x6C71C4, 0xD33682, 0x2AA198, 0xB58900, 0xDC322F].map { NSColor(hex: $0) }
    )

    static func of(_ scheme: Scheme) -> ChromeColors {
        switch scheme {
        case .standard: return standard
        case .solarized: return solarized
        }
    }

    /// The picked scheme's colours. Read in a SwiftUI view's body, it redraws the view when the pick changes.
    @MainActor static var current: ChromeColors { of(Settings.shared.scheme) }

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
    @MainActor static var hover: NSColor { current.hover }
    @MainActor static var selection: NSColor { current.selection }
    @MainActor static var chip: NSColor { current.chip }
    @MainActor static var added: NSColor { current.added }
    @MainActor static var removed: NSColor { current.removed }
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
    @MainActor static var difHover: Color { Color(Palette.hover) }
    @MainActor static var difSelection: Color { Color(Palette.selection) }
    @MainActor static var difChip: Color { Color(Palette.chip) }
    @MainActor static var difAdded: Color { Color(Palette.added) }
    @MainActor static var difRemoved: Color { Color(Palette.removed) }
    @MainActor static func status(_ kind: FileChange.Kind?) -> Color { Color(Palette.status(kind)) }
}

// MARK: - Code canvas theme

/// Pre-resolved CGColors for the code canvas, so drawing never touches dynamic colour lookup.
struct CanvasTheme {
    let scheme: Scheme
    let isDark: Bool
    let background: CGColor
    let text: CGColor
    let gutterText: CGColor
    let gutterTextStrong: CGColor
    let syntax: [CGColor]
    // Side-by-side follows the IntelliJ convention: blue = modified, green = inserted, grey = deleted.
    let modified: CGColor, modifiedWord: CGColor, modifiedMark: CGColor
    let added: CGColor, addedWord: CGColor, addedMark: CGColor
    let deleted: CGColor, deletedWord: CGColor, deletedMark: CGColor
    // Unified view uses the universal red/green.
    let removedLine: CGColor, removedWord: CGColor, removedMark: CGColor
    let selection: CGColor
    let searchMatch: CGColor
    let searchCurrent: CGColor
    let focusLine: CGColor
    let separator: CGColor
    let rulerThumb: CGColor
    let accent: CGColor

    private static func c(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor { NSColor(hex: hex, alpha: alpha).cgColor }

    static func of(_ scheme: Scheme, dark: Bool) -> CanvasTheme {
        switch scheme {
        case .standard: return dark ? .dark : .light
        case .solarized: return dark ? .solarizedDark : .solarizedLight
        }
    }

    static let dark = CanvasTheme(
        scheme: .standard,
        isDark: true,
        background: c(0x1E1F22),
        text: c(0xBCBEC4),
        gutterText: c(0x4E525A),
        gutterTextStrong: c(0xA1A5AD),
        syntax: [
            c(0xBCBEC4), // plain
            c(0xCF8E6D), // keyword
            c(0x6AAB73), // string
            c(0x7A7E85), // comment
            c(0x2AACB8), // number
            c(0xB3AE60), // annotation
            c(0x56A8F5), // function
            c(0xC77DBB), // constant
            c(0xD5B778), // tag
            c(0xBABABA), // attribute
        ],
        modified: c(0x3574F0, 0.20), modifiedWord: c(0x3574F0, 0.40), modifiedMark: c(0x5C92F7),
        added: c(0x3FA65A, 0.20), addedWord: c(0x3FA65A, 0.42), addedMark: c(0x57B46F),
        deleted: c(0x868A93, 0.20), deletedWord: c(0x868A93, 0.40), deletedMark: c(0x8E929B),
        removedLine: c(0xE5534B, 0.17), removedWord: c(0xE5534B, 0.38), removedMark: c(0xE5534B),
        selection: c(0x2F65CA, 0.55),
        searchMatch: c(0xE8B339, 0.35),
        searchCurrent: c(0xF5A623, 0.85),
        focusLine: c(0xFFFFFF, 0.06),
        separator: c(0x393B40),
        rulerThumb: c(0xFFFFFF, 0.12),
        accent: c(0x548AF7)
    )

    static let light = CanvasTheme(
        scheme: .standard,
        isDark: false,
        background: c(0xFFFFFF),
        text: c(0x1F2329),
        gutterText: c(0xB4B8C2),
        gutterTextStrong: c(0x5A5E69),
        syntax: [
            c(0x1F2329), // plain
            c(0x0033B3), // keyword
            c(0x067D17), // string
            c(0x8C8C8C), // comment
            c(0x1750EB), // number
            c(0x9E880D), // annotation
            c(0x00627A), // function
            c(0x871094), // constant
            c(0x0033B3), // tag
            c(0x174AD4), // attribute
        ],
        modified: c(0x3574F0, 0.13), modifiedWord: c(0x3574F0, 0.28), modifiedMark: c(0x3574F0),
        added: c(0x2DA44E, 0.15), addedWord: c(0x2DA44E, 0.32), addedMark: c(0x2DA44E),
        deleted: c(0x6E7481, 0.14), deletedWord: c(0x6E7481, 0.28), deletedMark: c(0x868B97),
        removedLine: c(0xE5534B, 0.12), removedWord: c(0xE5534B, 0.28), removedMark: c(0xE5534B),
        selection: c(0x3574F0, 0.28),
        searchMatch: c(0xF5C542, 0.45),
        searchCurrent: c(0xF59E0B, 0.90),
        focusLine: c(0x000000, 0.045),
        separator: c(0xEBECF0),
        rulerThumb: c(0x000000, 0.10),
        accent: c(0x3574F0)
    )

    // Solarized: text in base00 (light) or base0 (dark), comments in base1 or base01, keywords green, strings cyan,
    // numbers magenta, functions and tags blue, constants violet, annotations orange, attributes yellow.
    static let solarizedLight = CanvasTheme(
        scheme: .solarized,
        isDark: false,
        background: c(0xFDF6E3),
        text: c(0x657B83),
        gutterText: c(0x93A1A1),
        gutterTextStrong: c(0x586E75),
        syntax: [
            c(0x657B83), // plain
            c(0x859900), // keyword
            c(0x2AA198), // string
            c(0x93A1A1), // comment
            c(0xD33682), // number
            c(0xCB4B16), // annotation
            c(0x268BD2), // function
            c(0x6C71C4), // constant
            c(0x268BD2), // tag
            c(0xB58900), // attribute
        ],
        modified: c(0x268BD2, 0.15), modifiedWord: c(0x268BD2, 0.32), modifiedMark: c(0x268BD2),
        added: c(0x859900, 0.18), addedWord: c(0x859900, 0.38), addedMark: c(0x859900),
        deleted: c(0x93A1A1, 0.26), deletedWord: c(0x93A1A1, 0.48), deletedMark: c(0x93A1A1),
        removedLine: c(0xDC322F, 0.12), removedWord: c(0xDC322F, 0.28), removedMark: c(0xDC322F),
        selection: c(0x268BD2, 0.28),
        searchMatch: c(0xB58900, 0.28),
        searchCurrent: c(0xB58900, 0.62),
        focusLine: c(0x586E75, 0.07),
        separator: c(0xE6DFCB),
        rulerThumb: c(0x586E75, 0.16),
        accent: c(0x268BD2)
    )

    static let solarizedDark = CanvasTheme(
        scheme: .solarized,
        isDark: true,
        background: c(0x002B36),
        text: c(0x839496),
        gutterText: c(0x586E75),
        gutterTextStrong: c(0x93A1A1),
        syntax: [
            c(0x839496), // plain
            c(0x859900), // keyword
            c(0x2AA198), // string
            c(0x586E75), // comment
            c(0xD33682), // number
            c(0xCB4B16), // annotation
            c(0x268BD2), // function
            c(0x6C71C4), // constant
            c(0x268BD2), // tag
            c(0xB58900), // attribute
        ],
        modified: c(0x268BD2, 0.22), modifiedWord: c(0x268BD2, 0.42), modifiedMark: c(0x268BD2),
        added: c(0x859900, 0.22), addedWord: c(0x859900, 0.42), addedMark: c(0x859900),
        deleted: c(0x586E75, 0.34), deletedWord: c(0x586E75, 0.56), deletedMark: c(0x657B83),
        removedLine: c(0xDC322F, 0.20), removedWord: c(0xDC322F, 0.40), removedMark: c(0xDC322F),
        selection: c(0x268BD2, 0.40),
        searchMatch: c(0xB58900, 0.35),
        searchCurrent: c(0xB58900, 0.70),
        focusLine: c(0x93A1A1, 0.07),
        separator: c(0x1C454F),
        rulerThumb: c(0x93A1A1, 0.18),
        accent: c(0x268BD2)
    )

    func line(_ kind: Hunk.Kind) -> CGColor {
        switch kind {
        case .modified: return modified
        case .added: return added
        case .deleted: return deleted
        }
    }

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
