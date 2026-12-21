import XCTest
@testable import DifKit

/// A project's name in DiffCode (#127): shown in its folder's place, kept across launches, gone with the project.
final class ProjectNamesTests: XCTestCase {
    private var folder: URL!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("names-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder.appendingPathComponent("work/shop"), withIntermediateDirectories: true)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: folder) }

    func testWhatIsKeptOfWhatWasTyped() {
        XCTAssertEqual(ProjectNames.cleaned("  Shop App\n", folderName: "shop"), "Shop App")
        XCTAssertEqual(ProjectNames.cleaned("商城\r\n", folderName: "shop"), "商城")
        XCTAssertEqual(ProjectNames.cleaned("a\tb\nc", folderName: "shop"), "a b c", "one line")
        XCTAssertNil(ProjectNames.cleaned("", folderName: "shop"))
        XCTAssertNil(ProjectNames.cleaned("   ", folderName: "shop"), "nothing but spaces is no name")
        XCTAssertNil(ProjectNames.cleaned("shop", folderName: "shop"), "the folder's own name is no name of its own")
        XCTAssertEqual(ProjectNames.cleaned("Shop", folderName: "shop"), "Shop")
    }

    @MainActor func testNamesAreSavedAndReadBack() throws {
        let suite = "names-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let settings = Settings(defaults: defaults)
        XCTAssertEqual(settings.projectNames, [:])
        settings.projectNames = ["/code/shop": "Shop App", "ssh://me@example.com/srv/app": "服务器上的 app"]
        settings.save()
        XCTAssertEqual(Settings(defaults: defaults).projectNames, settings.projectNames)
    }

    @MainActor func testANameShowsInPlaceOfTheFolderAndClearingBringsItBack() throws {
        let store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let before = store.settings.projectNames
        defer {
            store.settings.projectNames = before
            store.settings.save()
        }
        let work = Project(url: folder.appendingPathComponent("work")), shop = Project(url: folder.appendingPathComponent("work/shop"))
        store.projects = [work, shop]

        store.askProjectName(shop)
        let request = try XCTUnwrap(store.dialog)
        XCTAssertEqual(request.input?.text, "shop", "the name it goes by now")
        XCTAssertNil(request.input?.selection, "all of it picked, ready to be typed over")
        request.onSubmit("  Shop App ")
        XCTAssertEqual(shop.name, "Shop App")
        XCTAssertEqual(shop.folderName, "shop")
        XCTAssertTrue(FileManager.default.fileExists(atPath: folder.appendingPathComponent("work/shop").path), "the folder is not touched")
        XCTAssertEqual(store.settings.projectNames[shop.key], "Shop App")
        XCTAssertEqual(Settings().projectNames[shop.key], "Shop App", "written for the next launch")

        // Under a folder of repositories it goes by its name, not by its path from there; found by either.
        XCTAssertEqual(store.groupTitle(shop, in: folder.path), "Shop App")
        XCTAssertEqual(store.projectMatches("Shop App"), [1])
        store.setDisplayName("Base", of: work)
        XCTAssertEqual(store.projectMatches("work"), [0], "still found by its folder's name")
        store.setDisplayName("", of: work)

        // Listed again (the next launch): it has its name at once.
        let again = Project(url: shop.url)
        store.addInstalled(again)
        defer { again.stopWatching() }
        XCTAssertEqual(again.name, "Shop App")

        store.setDisplayName("", of: shop)
        XCTAssertEqual(shop.name, "shop")
        XCTAssertNil(shop.displayName)
        XCTAssertNil(store.settings.projectNames[shop.key])
        XCTAssertEqual(store.groupTitle(shop, in: folder.path), "work/shop", "its path from the group again")
    }

    /// The main window's store; what it saves of the list is put back as it was after the test.
    @MainActor private func mainStore() -> AppStore {
        let defaults = UserDefaults.standard
        let listKeys = ["projects", "selectedProject", "projectGroups", "collapsedProjects", "setAsideProjects", "setAsideFolded"]
        let saved = listKeys.map { defaults.object(forKey: $0) }
        let store = AppStore()
        let before = store.settings.projectNames
        addTeardownBlock { @MainActor in
            store.settings.projectNames = before
            store.settings.save()
            for (key, value) in zip(listKeys, saved) { defaults.set(value, forKey: key) }
        }
        return store
    }

    /// Taken out of the list, its name goes too; a window of one folder's repositories leaves the names alone.
    @MainActor func testARemovedProjectLeavesNoName() throws {
        let store = mainStore()
        let shop = Project(url: folder.appendingPathComponent("work/shop"))
        store.projects = [shop]
        store.setDisplayName("Shop App", of: shop)

        let window = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
        let there = Project(url: shop.url)
        window.projects = [there]
        window.remove(there)
        XCTAssertEqual(store.settings.projectNames[shop.key], "Shop App")

        store.remove(shop)
        XCTAssertNil(store.settings.projectNames[shop.key])
        XCTAssertNil(Settings().projectNames[shop.key])
    }

    /// A top tab's × (#64) takes the names of what it held; its Undo brings them back.
    @MainActor func testTheUndoOfAClosedTabBringsTheNamesBack() throws {
        let store = mainStore()
        let shop = Project(url: folder.appendingPathComponent("work")), inner = Project(url: folder.appendingPathComponent("work/shop"))
        store.projects = [shop, inner]
        store.setDisplayName("Shop App", of: shop)
        store.setDisplayName("商城", of: inner)
        store.closeTab(shop.key)
        XCTAssertEqual(store.projects.count, 0)
        XCTAssertNil(store.settings.projectNames[inner.key])
        store.toastAction?.handler()
        defer { store.projects.forEach { $0.stopWatching() } }
        XCTAssertEqual(store.projects.map(\.name), ["Shop App", "商城"])
        XCTAssertEqual(Settings().projectNames[inner.key], "商城")
    }
}
