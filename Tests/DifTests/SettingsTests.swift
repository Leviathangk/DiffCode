import XCTest
@testable import DifKit

/// Preferences kept in the user defaults. The tests write to a defaults domain of their own, emptied before and after
/// each one, never to the test runner's.
final class SettingsTests: XCTestCase {
    private let suite = "DifTests.settings"
    private var defaults: UserDefaults!

    override func setUp() {
        super.setUp()
        defaults = UserDefaults(suiteName: suite)
        defaults.removePersistentDomain(forName: suite)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
        super.tearDown()
    }

    /// The terminals sit under the diff unless full width was picked (#38), also for whoever quit an earlier version:
    /// it wrote its full-width default at every quit.
    @MainActor
    func testTheTerminalsSitUnderTheDiffUnlessFullWidthWasPicked() {
        XCTAssertTrue(Settings(defaults: defaults).terminalUnderDiff, "a first launch")

        defaults.set(false, forKey: "terminalUnderDiff")
        let settings = Settings(defaults: defaults)
        XCTAssertTrue(settings.terminalUnderDiff, "what an earlier version wrote")

        settings.terminalUnderDiff = false
        settings.save()
        XCTAssertNil(defaults.object(forKey: "terminalUnderDiff"))
        XCTAssertFalse(Settings(defaults: defaults).terminalUnderDiff, "full width, as picked")

        settings.terminalUnderDiff = true
        settings.save()
        XCTAssertTrue(Settings(defaults: defaults).terminalUnderDiff)
    }
}
