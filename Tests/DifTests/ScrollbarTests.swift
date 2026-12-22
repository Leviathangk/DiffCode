import XCTest
@testable import DifKit

/// Settings → Scroll bars → Prominent: the ruler's block drawn strong enough to find at a glance.
@MainActor
final class ScrollbarTests: XCTestCase {
    func testOffByDefaultAndKept() {
        let defaults = ownDefaults()
        let settings = Settings(defaults: defaults)
        XCTAssertFalse(settings.prominentScrollbars)
        settings.prominentScrollbars = true
        settings.save()
        XCTAssertTrue(Settings(defaults: defaults).prominentScrollbars)
    }

    func testTheStrongThumbIsVisibleWhateverTheScheme() {
        // The built-in schemes' faint thumbs (#0000001A, #FFFFFF1F, Solarized's #586E7529) and a scheme with none.
        for alpha in [0.1, 0.12, 0.16, 0.0, 0.9] as [CGFloat] {
            let strong = CodeCanvasView.strongThumb(CGColor(gray: 0, alpha: alpha)).alpha
            XCTAssertTrue((0.3...0.45).contains(strong), "\(alpha) → \(strong)")
        }
    }
}
