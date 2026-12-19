import Foundation

/// Opening a terminal from a project's row (#121): its own row's right-click menu, its folder group's, or its tab's.
extension AppStore {
    /// A new terminal tab in the project's folder. The project comes on screen with it: the panel shows the current
    /// project's terminals.
    func openTerminal(in project: Project) {
        if project.id != selectedProjectID { select(project) }
        terminals.open(in: project)
    }

    /// A new terminal tab in a group's folder. A tab belongs to a project, so this one goes to the group's repository on
    /// screen; from elsewhere the group's changes come on screen first.
    func openTerminal(inGroup folder: String) {
        if !groupProjects(folder).contains(where: { $0.id == selectedProjectID }) { selectGroup(folder) }
        guard let project = currentProject, isInGroup(project, folder) else { return }
        terminals.open(in: project, directory: URL(projectKey: folder))
    }
}
