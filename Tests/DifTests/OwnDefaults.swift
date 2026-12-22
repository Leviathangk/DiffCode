import XCTest

extension XCTestCase {
    /// A name for settings of this test's own. It is a path, which keeps them in a temporary folder that goes when the
    /// test ends: under a plain name the system leaves a file in ~/Library/Preferences for good, empty as it may be.
    func ownDefaultsName() -> String {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("dif-defaults-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let name = folder.appendingPathComponent("settings").path
        addTeardownBlock {
            UserDefaults.standard.removePersistentDomain(forName: name)
            try? FileManager.default.removeItem(at: folder)
        }
        return name
    }

    func ownDefaults() -> UserDefaults { UserDefaults(suiteName: ownDefaultsName())! }
}
