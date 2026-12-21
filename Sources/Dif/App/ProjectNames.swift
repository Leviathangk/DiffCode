import Foundation

/// Names the user gives projects in DiffCode (#127). Only what DiffCode shows changes: the folder keeps its name.
enum ProjectNames {
    /// The name to keep for what was typed, on one line: nil, the folder's own name, for an empty one or for the
    /// folder's name itself.
    nonisolated static func cleaned(_ text: String, folderName: String) -> String? {
        let name = String(text.map { $0.isNewline || $0 == "\t" ? " " : $0 }).trimmingCharacters(in: .whitespaces)
        return name.isEmpty || name == folderName ? nil : name
    }
}

extension AppStore {
    /// Asks for the name the project goes by in DiffCode, with the one it has now picked, ready to be typed over.
    func askProjectName(_ project: Project) {
        var request = DialogRequest(style: .info, symbol: "pencil",
                                    title: L("Rename “\(project.name)”", "重命名“\(project.name)”"),
                                    message: L("The name it goes by in \(appName). The folder keeps its name, \(project.folderName); leave the field empty to go back to it.",
                                               "这是它在 \(appName) 里显示的名字，文件夹本身不改名（\(project.folderName)）。留空就恢复成文件夹的名字。"),
                                    confirmTitle: L("Rename", "重命名"))
        request.input = .init(placeholder: project.folderName, text: project.name)
        request.onSubmit = { [weak self, weak project] text in
            guard let self, let project else { return }
            self.setDisplayName(text, of: project)
        }
        ask(request)
    }

    /// Gives the project a name of its own in DiffCode, kept across launches; an empty one brings back its folder's.
    func setDisplayName(_ text: String, of project: Project) {
        let name = ProjectNames.cleaned(text, folderName: project.folderName)
        project.displayName = name
        settings.projectNames[project.key] = name
        settings.save()
    }

    /// The project's name is no longer wanted: it was taken out of the list.
    func forgetDisplayName(of project: Project) {
        guard settings.projectNames[project.key] != nil else { return }
        settings.projectNames[project.key] = nil
        settings.save()
    }

    /// Find Action's Rename Project…: the project on screen.
    func renameCurrentProject() {
        guard let project = currentProject else { return }
        askProjectName(project)
    }
}
