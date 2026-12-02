import AppKit
import XCTest
@testable import DifKit

/// The colour schemes Settings offers: DiffCode's own and Solarized, each with a light and a dark side.
@MainActor
final class SchemeTests: XCTestCase {
    /// Notifications are posted on the main thread here, so a plain counter is enough.
    private final class Counter: @unchecked Sendable { var count = 0 }

    private static func rgb(_ color: CGColor) -> UInt32 {
        let srgb = color.converted(to: CGColorSpace(name: CGColorSpace.sRGB)!, intent: .defaultIntent, options: nil)!
        let c = srgb.components!
        return UInt32((c[0] * 255).rounded()) << 16 | UInt32((c[1] * 255).rounded()) << 8 | UInt32((c[2] * 255).rounded())
    }

    private func rgb(_ color: NSColor, dark: Bool) -> UInt32 {
        var value: UInt32 = 0
        NSAppearance(named: dark ? .darkAqua : .aqua)!.performAsCurrentDrawingAppearance { value = Self.rgb(color.cgColor) }
        return value
    }

    func testEachSchemeHasALightAndADarkSide() {
        XCTAssertEqual(rgb(Palette.standard.window, dark: false), 0xFFFFFF)
        XCTAssertEqual(rgb(Palette.standard.window, dark: true), 0x1E1F22)
        XCTAssertEqual(rgb(Palette.solarized.window, dark: false), 0xFDF6E3, "base3")
        XCTAssertEqual(rgb(Palette.solarized.window, dark: true), 0x002B36, "base03")
        XCTAssertEqual(rgb(Palette.solarized.sidebar, dark: false), 0xEEE8D5, "base2")
        XCTAssertEqual(rgb(Palette.solarized.accent, dark: true), 0x268BD2)
        XCTAssertEqual(rgb(Palette.solarized.status(.modified), dark: false), 0x268BD2)
        XCTAssertEqual(rgb(Palette.solarized.status(nil), dark: false), rgb(Palette.solarized.textPrimary, dark: false))

        for (scheme, dark) in [(Scheme.standard, false), (.standard, true), (.solarized, false), (.solarized, true)] {
            let theme = CanvasTheme.of(scheme, dark: dark)
            XCTAssertEqual(theme.scheme, scheme)
            XCTAssertEqual(theme.isDark, dark)
            XCTAssertEqual(Self.rgb(theme.background), rgb(Palette.of(scheme).window, dark: dark), "the diff sits on the window's colour")
            XCTAssertEqual(theme.syntax.count, 10)
        }
        XCTAssertEqual(Self.rgb(CanvasTheme.solarizedLight.text), 0x657B83, "base00")
        XCTAssertEqual(Self.rgb(CanvasTheme.solarizedDark.text), 0x839496, "base0")
        XCTAssertEqual(Self.rgb(CanvasTheme.solarizedLight.syntax[1]), 0x859900, "keywords are green")
        XCTAssertEqual(Self.rgb(CanvasTheme.light.removedMark), 0xE5534B)
        XCTAssertEqual(TerminalTheme.solarizedLight.ansi, TerminalTheme.solarizedDark.ansi)
        XCTAssertEqual(TerminalTheme.solarizedLight.background, 0xFDF6E3)
        XCTAssertEqual(TerminalTheme.solarizedDark.background, 0x002B36)
    }

    /// Picking a scheme is saved, announced once, and reaches the terminals and the commit graph.
    func testChoosingASchemeIsSavedAndReachesTerminalsAndTheGraph() {
        let settings = Settings.shared
        let defaults = UserDefaults.standard
        let saved = defaults.persistentDomain(forName: Settings.domain)
        let before = settings.scheme
        let heard = Counter()
        let observer = NotificationCenter.default.addObserver(forName: .difSchemeChanged, object: nil, queue: nil) { _ in heard.count += 1 }
        defer {
            NotificationCenter.default.removeObserver(observer)
            settings.scheme = before
            if let saved { defaults.setPersistentDomain(saved, forName: Settings.domain) } else { defaults.removePersistentDomain(forName: Settings.domain) }
        }

        settings.chooseScheme(.standard)
        heard.count = 0
        settings.chooseScheme(.solarized)
        XCTAssertEqual(settings.scheme, .solarized)
        XCTAssertEqual(defaults.string(forKey: "colorScheme"), "solarized")
        XCTAssertEqual(heard.count, 1)
        settings.chooseScheme(.solarized)
        XCTAssertEqual(heard.count, 1, "the same pick again changes nothing")
        XCTAssertEqual(TerminalTheme.current(for: NSAppearance(named: .aqua)!).background, 0xFDF6E3)
        XCTAssertEqual(TerminalTheme.current(for: NSAppearance(named: .darkAqua)!).background, 0x002B36)
        XCTAssertEqual(Self.rgb(GraphLanes.color(0).cgColor), 0x268BD2)
        XCTAssertEqual(rgb(Palette.window, dark: false), 0xFDF6E3)

        settings.chooseScheme(.standard)
        XCTAssertEqual(defaults.string(forKey: "colorScheme"), "default")
        XCTAssertEqual(heard.count, 2)
        XCTAssertEqual(TerminalTheme.current(for: NSAppearance(named: .aqua)!).background, 0xFFFFFF)
        XCTAssertEqual(Self.rgb(GraphLanes.color(0).cgColor), 0x5C92F7)
    }
}
