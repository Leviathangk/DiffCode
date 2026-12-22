import AppKit
import SwiftUI

/// Which parts of the window show, and the floor plan that places them (#43).
extension AppStore {
    typealias Region = WindowLayout.Region

    /// The parts this window can show now: the list and the terminals need a project to show.
    var availableRegions: Set<Region> {
        var regions: Set<Region> = [.sidebar, .viewer]
        if let project = currentProject, !gitMissing, !project.needsAccess {
            regions.insert(.list)
            if AppEnvironment.hasTerminal { regions.insert(.terminal) }
        }
        return regions
    }

    /// The part's own switch.
    func isOn(_ region: Region) -> Bool {
        switch region {
        case .sidebar: sidebarVisible
        case .list: listVisible
        case .viewer: viewerVisible
        case .terminal: terminals.isVisible
        }
    }

    /// What shows: the parts switched on that can show. Without a project (or git, or access to it) the viewer's place
    /// holds the welcome or the notice, whatever its switch says; and a window never shows nothing.
    var shownRegions: Set<Region> {
        var shown = availableRegions.filter(isOn)
        if gitMissing || currentProject.map({ $0.needsAccess }) ?? true { shown.insert(.viewer) }
        if shown.isEmpty { shown.insert(.viewer) }
        return shown
    }

    /// The plan with what shows, at a size where everything fits: what lies in which corner does not depend on how big
    /// the window is.
    var layoutShape: WindowLayout.Solution {
        WindowLayout.solve(settings.layout, shown: shownRegions, in: CGRect(x: 0, y: 0, width: 4000, height: 3000),
                           sizes: settings.layoutSizes)
    }

    /// The part's header is the leftmost thing in the title bar, so it leaves room for the traffic lights. The sidebar
    /// does that of its own. With the projects as tabs (#64) the tabs' row is the title bar, and no header is in it.
    func isUnderTrafficLights(_ region: Region) -> Bool {
        !isFullScreen && !usesTabs && folders == nil && region != .sidebar && layoutShape.topLeft == region
    }

    /// The part's header carries the layout button: the viewer's, or with the viewer hidden, the top right one.
    func hostsSwitches(_ region: Region) -> Bool { folders == nil && layoutShape.switchesHost == region }

    /// The part's top edge is the window's, so its header lies in the title bar's row (below the tabs, #64, it does not).
    func isAtTop(_ region: Region) -> Bool { !usesTabs && folders == nil && layoutShape.atTop(region) }

    // MARK: Switching

    /// A part's switch was clicked: shows or hides it. With ⌥, shows that part alone, and a second ⌥-click puts back
    /// what showed before.
    func clickSwitch(_ region: Region, alone: Bool = (NSApp.currentEvent?.modifierFlags ?? NSEvent.modifierFlags).contains(.option)) {
        if alone { return showAlone(region) }
        switch region {
        case .sidebar: toggleSidebar()
        case .list: toggleList()
        case .viewer: toggleViewer()
        case .terminal:
            // A switch, unlike ⌥F12: a terminal on screen hides even when the keyboard is elsewhere.
            if terminals.isVisible { hideTerminals() } else { terminals.toggle() }
        }
    }

    /// The last part that shows stays: hiding it would leave the window empty.
    func canHide(_ region: Region) -> Bool {
        let shown = shownRegions
        return !shown.contains(region) || shown.count > 1
    }

    private func refuseHiding() {
        NSSound.beep()
        showToast(L("One part of the window always stays", "窗口里至少要留一块"))
    }

    func toggleViewer() {
        guard availableRegions.contains(.list) else { return }
        if viewerVisible {
            guard canHide(.viewer) else { return refuseHiding() }
            let hadFocus = viewerHasFocus
            panelsBeforeMaximize = nil
            withAnimation(.snappy(duration: 0.2)) { viewerVisible = false }
            if hadFocus { focusAfterHiding() }
        } else {
            withAnimation(.snappy(duration: 0.2)) { viewerVisible = true }
        }
    }

    /// The last part that showed went away by itself (its last terminal was closed): the viewer comes back.
    func ensureSomethingShows() {
        if availableRegions.filter(isOn).isEmpty { viewerVisible = true }
    }

    func hideTerminals() {
        guard canHide(.terminal) else { return refuseHiding() }
        terminals.hide()
    }

    /// Shows the viewer if it was hidden, as picking a file to look at does (⏎ or a double-click in a list).
    func revealViewer() {
        guard !viewerVisible, availableRegions.contains(.viewer) else { return }
        withAnimation(.snappy(duration: 0.2)) { viewerVisible = true }
    }

    /// Only this part shows (⌥-click on its switch); again, and what showed before comes back.
    func showAlone(_ region: Region) {
        guard availableRegions.contains(region) else { return }
        let shown = shownRegions
        if shown == [region] {
            apply(panelsBeforeMaximize ?? availableRegions)
            panelsBeforeMaximize = nil
        } else {
            panelsBeforeMaximize = shown
            apply([region])
        }
    }

    /// ⇧⌘F12: the viewer alone, and back.
    func toggleMaximizeViewer() { showAlone(.viewer) }

    private func apply(_ regions: Set<Region>) {
        let hadFocus = keyboardRegion
        withAnimation(.snappy(duration: 0.2)) {
            sidebarVisible = regions.contains(.sidebar)
            listVisible = regions.contains(.list)
            viewerVisible = regions.contains(.viewer)
            terminals.isVisible = regions.contains(.terminal)
        }
        // Brought back without taking the keyboard, with a shell if the project has none yet.
        if regions.contains(.terminal), let project = currentProject, !terminals.hasSessions(project) {
            terminals.open(in: project, takeFocus: false)
        }
        if let hadFocus, !regions.contains(hadFocus) { focusAfterHiding() }
    }

    /// Lays the window out by another floor plan. Every window follows: the plan is one setting.
    func setLayout(_ preset: WindowLayout.Preset) {
        guard settings.layout != preset else { return }
        withAnimation(.snappy(duration: 0.25)) { settings.layout = preset }
        settings.save()
    }

    // MARK: Focus

    /// The part the keyboard is in, as far as it can tell.
    var keyboardRegion: Region? {
        if viewerHasFocus { return .viewer }
        if terminals.focusedID != nil { return .terminal }
        guard let name = focusedListName else { return nil }
        return KeyboardListName.isSidebar(name) ? .sidebar : .list
    }

    var viewerHasFocus: Bool {
        guard let responder = window?.firstResponder as? NSView else { return false }
        if let container = viewer.container, responder.isDescendant(of: container) { return true }
        if let page = viewer.markdownView, responder.isDescendant(of: page) { return true }
        return false
    }

    /// A part with the keyboard was hidden: the keyboard goes to what shows, the viewer first.
    func focusAfterHiding() {
        let shown = shownRegions
        if shown.contains(.viewer), viewerVisible {
            viewer.focusCanvas()
        } else if shown.contains(.list) {
            focusList()
        } else if shown.contains(.sidebar), currentProject != nil {
            focusTree()
        } else if shown.contains(.terminal), let project = currentProject, let session = terminals.active(for: project) {
            terminals.focus(session)
        } else {
            window?.makeFirstResponder(nil)
        }
    }
}
