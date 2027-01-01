import AppKit
import Observation

// MARK: - Quick open (Search Everywhere / Go to File / Find Action / Recent Files)

@MainActor
@Observable
final class QuickOpenModel {
    /// `branches`: the branches and tags to compare the working tree with (Compare with Branch…).
    /// `stashes`: the stash list.
    /// `merge`: the branches to merge into the current one (Git ▸ Merge…, #133).
    /// `remoteBranches`: where to push to or pull from (#143).
    enum Scope: Equatable { case all, projects, files, actions, recent, branches, stashes, merge, remoteBranches }

    enum Item: Identifiable {
        case file(projectID: UUID, path: String, positions: [Int], kind: FileChange.Kind?)
        case project(projectID: UUID, positions: [Int])
        /// A folder, or a file git ignores.
        case place(projectID: UUID, TypedPath.Place)
        /// `english`: the name it was found by, where that is not the one on screen.
        case action(AppCommand, english: String?)
        /// A branch or tag to compare with; `positions` are the matched characters of its short name.
        case ref(GitRef, positions: [Int])
        /// Whatever was typed, taken as a commit to compare with.
        case revision(String)
        /// A stash, to look at; `positions` are the matched characters of its title.
        case stash(StashEntry, positions: [Int])
        /// Stash Changes…, at the top of the stash list.
        case stashChanges(count: Int)
        /// A branch the remote does not have yet, to push to (#143).
        case newRemoteBranch(Git.RemoteBranch)

        var id: String {
            switch self {
            case .file(let project, let path, _, _): return "f:\(project.uuidString):\(path)"
            case .project(let project, _): return "project:\(project.uuidString)"
            case .place(let project, let place): return "p:\(project.uuidString):\(place.path)"
            case .action(let command, _): return "a:" + command.id
            case .ref(let ref, _): return "r:" + ref.name
            case .revision(let text): return "v:" + text
            case .stash(let entry, _): return "s:" + entry.hash
            case .stashChanges: return "s:new"
            case .newRemoteBranch(let target): return "n:" + target.name
            }
        }
    }

    /// A branch, tag or commit to compare.
    struct Compared: Equatable {
        /// A full ref name, a hash, or a commit as it was typed.
        var name: String
        /// "main", "v1.0", "a1b2c3d".
        var title: String
        /// Here or on a remote. Two branches are compared from where they forked, a tag or a commit as it stands.
        var isBranch: Bool

        init(name: String, title: String, isBranch: Bool) { (self.name, self.title, self.isBranch) = (name, title, isBranch) }
        init(_ ref: GitRef) { self.init(name: ref.name, title: ref.shortName, isBranch: ref.kind != .tag) }
        init(_ commit: Commit) { self.init(name: commit.hash, title: commit.shortHash, isBranch: false) }
    }

    var scope: Scope = .all
    /// What `branches` finds something to compare with: what "Compare with Branch…" was chosen on, or nil for the working
    /// tree. Each opening says it anew.
    private(set) var compared: Compared?
    var query = ""
    var items: [Item] = []
    var selected = 0
    var focusToken = 0
    var isIndexing = false
    /// The path typed is in none of the projects.
    var isOutside = false

    @ObservationIgnored weak var store: AppStore?
    /// What git ignores in the projects searched, read once each time the window opens.
    @ObservationIgnored private var ignored: [UUID: [String]] = [:]
    @ObservationIgnored private var ignoredReads: [UUID: Task<[String], Never>] = [:]
    /// The folders of the files searched last.
    @ObservationIgnored private var folders: (of: [String], list: [String]) = ([], [])
    @ObservationIgnored private var searchTask: Task<Void, Never>?
    /// The branches and tags offered for comparing, read as the picker opens.
    @ObservationIgnored private var refs: [GitRef]?
    /// The stash list, read as it opens.
    @ObservationIgnored private var stashList: [StashEntry]?
    /// Git ▸ Merge…'s boxes (#133), kept while DiffCode runs, as the IDE's dialog keeps them.
    var mergeOptions = Git.MergeOptions()
    /// The branch Git ▸ Merge… merges into, for its header.
    var mergeTarget = ""
    /// What a remote branch is picked for, and the project it is in, which need not be the one shown (#143).
    var remoteUse = RemoteBranchUse.pull
    @ObservationIgnored var remoteProjectID: UUID?
    @ObservationIgnored private var remotes: [String] = []

    /// The project whose branches are listed.
    private var branchProject: Project? {
        scope == .remoteBranches ? remoteProjectID.flatMap { store?.project($0) } : store?.currentProject
    }

    func prepare(scope: Scope, comparing compared: Compared? = nil) {
        self.scope = scope
        self.compared = compared
        // Like IntelliJ, reopening keeps the previous query selected so typing replaces it.
        if scope == .recent || scope == .actions || scope == .branches || scope == .stashes || scope == .merge || scope == .remoteBranches { query = "" }
        if scope == .branches || scope == .merge || scope == .remoteBranches { refs = nil }
        if scope == .stashes { stashList = nil }
        (ignored, ignoredReads) = ([:], [:])
        focusToken += 1
        update()
    }

    func setScope(_ scope: Scope) {
        guard scope != self.scope else { return }
        self.scope = scope
        update()
    }

    func cycleScope(_ delta: Int) {
        guard scope != .branches, scope != .stashes, scope != .merge, scope != .remoteBranches, store?.hasNoProjects != true else { return }
        let order: [Scope] = [.all, .projects, .files, .actions]
        let index = order.firstIndex(of: scope) ?? 0
        setScope(order[(index + delta + order.count) % order.count])
    }

    /// Splits a trailing ":123" line number off the query.
    private func parse(_ raw: String) -> (text: String, line: Int?) {
        TypedPath.withoutLine(raw.trimmingCharacters(in: .whitespaces))
    }

    /// The project a typed path is in, and its path there: the one on screen unless it is a path into another. Nil for one
    /// that is in none.
    private func holder(of typed: TypedPath, from project: Project) -> (project: Project, path: String)? {
        guard let store else { return nil }
        let there = project.url.sshTarget
        if typed.isWhole {
            let path = TypedPath.plain(typed.text)
            return store.projectHolding(path, on: there) ?? (there == nil ? nil : store.projectHolding(path, on: nil))
                ?? Set(store.projects.compactMap(\.url.sshTarget)).lazy.compactMap { store.projectHolding(path, on: $0) }.first
        }
        guard typed.text.contains("/") || typed.text == ".." else { return (project, typed.text) }
        let found = store.projectHolding(TypedPath.plain(project.url.remotePath + "/" + typed.text), on: there)
        // Another repository's own folder may as well be the beginning of a name.
        return found?.path == "" && typed.text != ".." ? (project, typed.text) : found
    }

    private func folders(of files: [String]) async -> [String] {
        // Compared at no cost: the list is the same one until the project reads it again.
        if folders.of != files { folders = (files, await Task.detached { TypedPath.folders(of: files) }.value) }
        return folders.list
    }

    private func ignoredEntries(in project: Project) async -> [String] {
        let read = ignoredReads[project.id] ?? Task { [url = project.url] in await Git.listIgnored(in: url) }
        ignoredReads[project.id] = read
        let list = await read.value
        if ignoredReads[project.id] == read { ignored[project.id] = list }
        return list
    }

    /// The most projects listed among files and actions.
    static let projectsInAll = 3

    /// The projects that `text` finds, best first. On their own tab they are found as in the sidebar: by their group and by
    /// the folders they are in, too. Among files and actions, where it is mostly a file one is after, only by their name or
    /// their folder's, a few at the most, and without the one on screen, which has nowhere to go. They come first there
    /// (`leads`) only when a name begins with what was typed.
    private func projectItems(matching text: String, in store: AppStore) -> (items: [Item], leads: Bool) {
        let listed = store.projectsAsListed
        guard !text.isEmpty else { return (listed.map { .project(projectID: $0.id, positions: []) }, true) }
        let query = Array(text.lowercased().utf8).filter { $0 != 32 }
        let found = scope == .projects ? Set(store.projectMatches(text).map { store.projects[$0].id }) : nil
        let shown = store.groupInView == nil ? store.selectedProjectID : nil
        var ranked: [(item: Item, leads: Bool, score: Int, place: Int)] = []
        for (place, project) in listed.enumerated() {
            // Named in DiffCode (#127): found by its folder's name too.
            let names = project.folderName == project.name ? [project.name] : [project.name, project.folderName]
            guard found?.contains(project.id) ?? (project.id != shown && ProjectTree.matches(names, query: text)) else { continue }
            let leads = names.contains { $0.range(of: text, options: [.anchored, .caseInsensitive, .diacriticInsensitive, .widthInsensitive]) != nil }
            let score = names.compactMap { Fuzzy.match(query: query, candidate: $0, wantPositions: false)?.score }.max() ?? .min
            let positions = Fuzzy.match(query: query, candidate: project.name, wantPositions: true)?.positions ?? []
            ranked.append((.project(projectID: project.id, positions: positions), leads, score, place))
        }
        ranked.sort { a, b in
            if a.leads != b.leads { return a.leads }
            return a.score != b.score ? a.score > b.score : a.place < b.place
        }
        return (ranked.prefix(scope == .projects ? ranked.count : Self.projectsInAll).map(\.item), ranked.first?.leads == true)
    }

    func update() {
        searchTask?.cancel()
        isOutside = false
        guard let store else { return }
        let (text, _) = parse(query)
        let project = store.currentProject
        if scope == .branches || scope == .merge || scope == .remoteBranches {
            updateBranches(text, in: branchProject)
            return
        }
        if scope == .stashes {
            updateStashes(query.trimmingCharacters(in: .whitespaces), in: project)
            return
        }
        let (projects, leads) = scope == .projects || (scope == .all && !text.isEmpty) ? projectItems(matching: text, in: store) : ([], false)
        var actions: [Item] = []
        if scope == .actions || scope == .all {
            if !text.isEmpty {
                actions = store.commands(named: text.lowercased()).map { .action($0.command, english: $0.english) }
            } else if scope == .actions {
                actions = store.offeredCommands.map { .action($0, english: nil) }
            }
        }
        if scope == .projects || scope == .actions {
            items = scope == .projects ? projects : actions
            selected = 0
            return
        }
        guard let project else {
            items = projects + actions
            selected = 0
            return
        }

        if text.isEmpty {
            // No query: recently viewed files first, then everything with local changes.
            var seen = Set<String>()
            var list: [Item] = []
            for entry in store.recent {
                guard let owner = store.project(entry.projectID), scope == .recent || owner.id == project.id else { continue }
                if seen.insert(owner.id.uuidString + entry.path).inserted {
                    let kind = owner.changedFiles.first { $0.path == entry.path }?.kind
                    list.append(.file(projectID: owner.id, path: entry.path, positions: [], kind: kind))
                }
            }
            for change in project.changedFiles where seen.insert(project.id.uuidString + change.path).inserted {
                list.append(.file(projectID: project.id, path: change.path, positions: [], kind: change.kind))
            }
            items = Array(list.prefix(60))
            selected = min(selected, max(0, items.count - 1))
            if scope == .recent, items.count > 1 { selected = 1 } // ⌘E then ↩ flips to the previous file
            return
        }

        let typed = TypedPath(query)
        // One in no project is searched for as it was typed: "/pay" finds src/pay.
        let held = holder(of: typed, from: project)
        let (owner, path) = held ?? (project, typed.text)
        let kinds = Dictionary(owner.changedFiles.map { ($0.path, $0.kind) }, uniquingKeysWith: { first, _ in first })
        if typed.isWhole, held != nil { actions = [] }
        isIndexing = owner.cachedFiles == nil
        // What was listed stays until the files are found, a moment later: a list that empties at every letter flickers, and
        // Return would meet an action. Where they are still to be read, over SSH say, the projects need not wait for them.
        let isWaiting = isIndexing
        if isWaiting {
            items = projects
            selected = 0
        }
        searchTask = Task { @MainActor [weak self] in
            let files = await owner.files()
            guard let folders = await self?.folders(of: files) else { return }
            // Shown at once, and again with what takes longer to find; the row picked meanwhile stays picked.
            @MainActor func show(ignored: [String] = [], onDisk: TypedPath.Place? = nil, again: Bool) async -> [TypedPath.Place] {
                let places = await Task.detached(priority: .userInitiated) {
                    TypedPath.find(path, wantsFolder: typed.wantsFolder, isWhole: typed.isWhole, files: files, folders: folders,
                                   ignored: ignored, onDisk: onDisk)
                }.value
                guard let self, !Task.isCancelled else { return places }
                let picked = (again || isWaiting) && self.selected > 0 && self.selected < self.items.count ? self.items[self.selected].id : nil
                self.isIndexing = false
                let found: [Item] = places.map { place in
                    place.isFolder || place.isIgnored ? .place(projectID: owner.id, place)
                        : .file(projectID: owner.id, path: place.path, positions: place.positions, kind: kinds[place.path])
                }
                self.items = (leads ? projects + found : found + projects) + actions
                self.selected = self.items.firstIndex { $0.id == picked } ?? 0
                self.isOutside = held == nil && typed.isWhole && self.items.isEmpty
                return places
            }
            guard !Task.isCancelled else { return }
            let known = self?.ignored[owner.id]
            var places = await show(ignored: known ?? [], again: false)
            guard !Task.isCancelled, !path.isEmpty, let ignored = await self?.ignoredEntries(in: owner), !Task.isCancelled else { return }
            if known == nil, !ignored.isEmpty { places = await show(ignored: ignored, again: true) }
            // A path git lists nothing at: in an ignored folder, or an empty one.
            guard !Task.isCancelled, held != nil, typed.isWhole || path.contains("/"), !places.contains(where: { $0.path == path }),
                  !path.split(separator: "/").contains(".git") else { return }
            // Asked of another computer only once typing stops.
            if owner.isRemote { try? await Task.sleep(nanoseconds: 200_000_000) }
            guard !Task.isCancelled, let isFolder = await HostFiles.isDirectory(owner.url.appendingPathComponent(path)), isFolder || !typed.wantsFolder else { return }
            let place = TypedPath.Place(path: path, isFolder: isFolder, isIgnored: TypedPath.isIgnored(path, by: ignored), positions: Array(0..<path.utf8.count))
            _ = await show(ignored: ignored, onDisk: place, again: true)
        }
    }

    /// The picker of what to compare with: local branches first (the current one at the top), then remote ones and
    /// tags; and, once something is typed that names none of them, that text as a commit.
    private func updateBranches(_ text: String, in project: Project?) {
        guard let project else {
            items = []
            return
        }
        guard let refs else {
            isIndexing = true
            items = []
            searchTask = Task { @MainActor [weak self] in
                let refs = (try? await Git.refs(in: project.url)) ?? []
                let remotes = self?.scope == .remoteBranches ? await Git.remotes(in: project.url) : []
                guard let self, !Task.isCancelled, self.scope == .branches || self.scope == .merge || self.scope == .remoteBranches else { return }
                self.remotes = remotes
                self.isIndexing = false
                self.refs = refs
                self.update()
            }
            return
        }
        let sorted: [GitRef]
        if scope == .merge {
            sorted = Self.mergeCandidates(refs, favorites: store?.settings.branchFavorites[project.url.projectKey] ?? [:])
        } else if scope == .remoteBranches {
            sorted = Self.mergeCandidates(refs.filter { $0.kind == .remote }, favorites: store?.settings.branchFavorites[project.url.projectKey] ?? [:])
        } else {
            let order: [GitRef.Kind] = [.local, .remote, .tag]
            sorted = refs.filter { $0.name != compared?.name }.enumerated().sorted { a, b in
                if a.element.isHead != b.element.isHead { return a.element.isHead }
                let ka = order.firstIndex(of: a.element.kind) ?? 0, kb = order.firstIndex(of: b.element.kind) ?? 0
                return ka != kb ? ka < kb : a.offset < b.offset
            }.map(\.element)
        }
        var list: [Item]
        if text.isEmpty {
            list = sorted.prefix(200).map { .ref($0, positions: []) }
        } else {
            var byName: [String: GitRef] = [:]
            for ref in sorted where byName[ref.shortName] == nil { byName[ref.shortName] = ref }
            list = Fuzzy.rank(query: text, in: sorted.map(\.shortName), limit: 80).compactMap { ranked in
                byName[ranked.path].map { .ref($0, positions: ranked.positions) }
            }
            if scope != .remoteBranches, byName[text] == nil, !text.hasPrefix("-") { list.append(.revision(text)) }
        }
        if scope == .remoteBranches {
            let new = Self.newRemoteBranches(for: remoteUse, typed: text, existing: Set(sorted.map(\.shortName)), remotes: remotes)
                .map(Item.newRemoteBranch)
            // Its own name on a remote that lacks it is the likely one; a name being typed may still turn into one listed.
            list = text.isEmpty ? new + list : list + new
        }
        items = list
        selected = 0
    }

    /// What Git ▸ Merge… offers (#133): the branches but the current one, as the IDE's dialog lists them; favourites
    /// (the Git graph's stars, main and master unless unstarred) first, then local branches, then remote ones, each
    /// most recent first (as `refs` come). Tags and commits are typed.
    nonisolated static func mergeCandidates(_ refs: [GitRef], favorites: [String: Bool]) -> [GitRef] {
        func favorite(_ ref: GitRef) -> Bool {
            if let choice = favorites[ref.name] { return choice }
            let path = ref.kind == .remote
                ? ref.name.dropFirst("refs/remotes/".count).split(separator: "/").dropFirst().joined(separator: "/")
                : String(ref.name.dropFirst("refs/heads/".count))
            return path == "main" || path == "master"
        }
        let branches = refs.enumerated().filter { $0.element.kind != .tag && !($0.element.kind == .local && $0.element.isHead) }
        return branches.sorted { a, b in
            let fa = favorite(a.element), fb = favorite(b.element)
            if fa != fb { return fa }
            if a.element.kind != b.element.kind { return a.element.kind == .local }
            return a.offset < b.offset
        }.map(\.element)
    }

    /// The stash list, newest first, under Stash Changes… while there is something to stash.
    private func updateStashes(_ text: String, in project: Project?) {
        guard let project else {
            items = []
            return
        }
        guard let stashList else {
            isIndexing = true
            items = []
            searchTask = Task { @MainActor [weak self] in
                let list = await Git.stashes(in: project.url)
                guard let self, !Task.isCancelled, self.scope == .stashes else { return }
                self.isIndexing = false
                self.stashList = list
                self.update()
            }
            return
        }
        var list: [Item] = []
        if text.isEmpty {
            if !project.changedFiles.isEmpty { list.append(.stashChanges(count: project.changedFiles.count)) }
            list += stashList.map { .stash($0, positions: []) }
        } else {
            // Matched against the title, then where it was made ("main"), as typed.
            let titles = stashList.map { $0.title + "  " + ($0.branch ?? "") }
            let ranked = Fuzzy.rank(query: text, in: titles, limit: 80)
            let byTitle = Dictionary(zip(titles, stashList), uniquingKeysWith: { first, _ in first })
            list = ranked.compactMap { match in byTitle[match.path].map { .stash($0, positions: match.positions) } }
        }
        items = list
        // Straight to the newest stash rather than to Stash Changes….
        selected = list.count > 1 && text.isEmpty && !project.changes.isEmpty ? 1 : 0
    }

    func move(_ delta: Int) {
        guard !items.isEmpty else { return }
        selected = (selected + delta + items.count) % items.count
    }

    func activate(_ index: Int? = nil) {
        guard let store else { return }
        let target = index ?? selected
        guard target >= 0, target < items.count else { return }
        let line = TypedPath(query).line
        switch items[target] {
        case .file(let projectID, let path, _, _):
            guard let project = store.project(projectID) else { return }
            store.dismissPopup(restoreFocus: false)
            store.openFile(in: project, path: path, line: line)
            store.viewer.focusCanvas()
        case .project(let projectID, _):
            guard let project = store.project(projectID) else { return }
            store.dismissPopup(restoreFocus: false)
            // The terminals over the whole window would hide it. On to its changes, as from the search in the sidebar.
            store.terminals.leaveMaximized()
            store.select(project)
            if store.listVisible { store.focusList() }
        case .place(let projectID, let place):
            guard let project = store.project(projectID) else { return }
            store.dismissPopup(restoreFocus: false)
            guard !place.isFolder else { return store.goToFolder(place.path, isIgnored: place.isIgnored, in: project) }
            store.openFile(in: project, path: place.path, line: line)
            store.viewer.focusCanvas()
        case .action(let command, _):
            store.dismissPopup()
            command.action()
        case .ref(let ref, _) where scope == .merge:
            store.dismissPopup()
            if let project = store.currentProject { store.merge(ref.name, title: ref.shortName, in: project, options: mergeOptions) }
        case .revision(let text) where scope == .merge:
            store.dismissPopup()
            if let project = store.currentProject { store.merge(text, title: text, in: project, options: mergeOptions) }
        case .ref(let ref, _) where scope == .remoteBranches:
            store.dismissPopup()
            if let project = branchProject, let named = Git.splitRemoteBranch(ref.shortName, remotes: remotes) {
                store.remoteBranchPicked(.init(remote: named.remote, branch: named.branch), for: remoteUse, in: project)
            }
        case .newRemoteBranch(let target):
            store.dismissPopup()
            if let project = branchProject { store.remoteBranchPicked(target, for: remoteUse, in: project) }
        case .ref(let ref, _):
            store.compare(compared, with: .init(ref))
        case .revision(let text):
            store.compare(compared, with: .init(name: text, title: text, isBranch: false))
        case .stash(let entry, _):
            store.showStash(entry)
        case .stashChanges:
            store.dismissPopup()
            store.stashChanges()
        }
    }
}

// MARK: - Find in Files

@MainActor
@Observable
final class FindInPathModel {
    struct Hit: Identifiable {
        let id: Int
        var projectID: UUID
        var path: String
        var line: Int
        var text: String
        /// Match range within `text`, in UTF-16 units.
        var match: Range<Int>?
    }

    static let limit = 3000

    var query = ""
    var options = GrepOptions()
    var allProjects = false
    var hits: [Hit] = []
    var fileCount = 0
    var selected = 0
    var isSearching = false
    var truncated = false
    var focusToken = 0
    var previewDocument: DiffDocument?
    var previewPath = ""
    var errorText: String?

    @ObservationIgnored weak var store: AppStore?
    @ObservationIgnored weak var previewContainer: CodeScrollContainer?
    @ObservationIgnored private var searchTask: Task<Void, Never>?
    @ObservationIgnored private var previewTask: Task<Void, Never>?
    @ObservationIgnored private var debounce: DispatchWorkItem?
    @ObservationIgnored private var generation = 0
    /// Files with results in the search under way (projects can share relative paths, hence the project prefix).
    @ObservationIgnored private var searchFiles: Set<String> = []
    @ObservationIgnored private var previewKey = ""
    /// The project the results on screen were searched in (nil: every project).
    @ObservationIgnored private(set) var searchedProjectID: UUID?

    func prepare(seed: String?) {
        if let seed { query = seed }
        focusToken += 1
        // Results from another project are searched again in this one: opening one would switch projects.
        let stale = !allProjects && searchedProjectID != store?.currentProject?.id
        if seed != nil || (!query.isEmpty && (hits.isEmpty || stale)) { search() }
    }

    func queryChanged() {
        debounce?.cancel()
        let work = DispatchWorkItem { [weak self] in self?.search() }
        debounce = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12, execute: work)
    }

    func search() {
        debounce?.cancel()
        searchTask?.cancel()
        generation += 1
        let token = generation
        let pattern = query
        hits = []
        fileCount = 0
        selected = 0
        truncated = false
        errorText = nil
        guard let store, pattern.count >= 2 || (pattern.count == 1 && !pattern.unicodeScalars.allSatisfy { $0.isASCII }) else {
            isSearching = false
            setPreview(nil)
            return
        }
        if options.regex, (try? NSRegularExpression(pattern: pattern)) == nil {
            errorText = L("Invalid regular expression", "正则表达式无效")
            isSearching = false
            return
        }
        let targets = allProjects ? store.projects : [store.currentProject].compactMap { $0 }
        searchedProjectID = allProjects ? nil : store.currentProject?.id
        let options = self.options
        let highlighter = Self.matcher(pattern: pattern, options: options)
        isSearching = true

        searchFiles = []
        // The model lives as long as the app; a newer search cancels this one.
        searchTask = Task { @MainActor [self] in
            for project in targets {
                if Task.isCancelled { return }
                let remaining = Self.limit - hits.count
                if remaining <= 0 { break }
                let projectID = project.id
                // git grep streams results; each batch hops to the main thread and is appended immediately.
                try? await Git.grep(pattern, options: options, in: project.url, limit: remaining) { batch in
                    let converted = batch.map { hit -> (GrepHit, Range<Int>?) in (hit, highlighter(hit.text, hit.column)) }
                    DispatchQueue.main.async {
                        MainActor.assumeIsolated {
                            guard self.generation == token else { return }
                            self.append(converted, projectID: projectID)
                        }
                    }
                }
            }
            // Let the last batch land before declaring the search finished.
            try? await Task.sleep(nanoseconds: 30_000_000)
            guard generation == token, !Task.isCancelled else { return }
            isSearching = false
            truncated = hits.count >= Self.limit
            if hits.isEmpty { setPreview(nil) }
        }
    }

    /// Adds a batch of results as it arrives.
    private func append(_ batch: [(GrepHit, Range<Int>?)], projectID: UUID) {
        let first = hits.isEmpty
        for (hit, match) in batch {
            let trimmed = Self.trimLeading(hit.text, match: match)
            hits.append(Hit(id: hits.count, projectID: projectID, path: hit.path, line: hit.line,
                            text: trimmed.text, match: trimmed.match))
            searchFiles.insert(projectID.uuidString + hit.path)
        }
        fileCount = searchFiles.count
        if first, !hits.isEmpty { loadPreview() }
    }

    /// Finds the match on a result line so it can be emphasised. Runs on the thread reading git's output.
    private static func matcher(pattern: String, options: GrepOptions) -> @Sendable (String, Int) -> Range<Int>? {
        var regexOptions: NSRegularExpression.Options = options.caseSensitive ? [] : [.caseInsensitive]
        var source = pattern
        if !options.regex {
            regexOptions.insert(.ignoreMetacharacters)
        }
        if options.wholeWord {
            source = "\\b" + (options.regex ? "(?:\(pattern))" : NSRegularExpression.escapedPattern(for: pattern)) + "\\b"
            regexOptions.remove(.ignoreMetacharacters)
        }
        let regex = try? NSRegularExpression(pattern: source, options: regexOptions)
        return { text, _ in
            guard let regex else { return nil }
            let ns = text as NSString
            let found = regex.rangeOfFirstMatch(in: text, range: NSRange(location: 0, length: ns.length))
            guard found.location != NSNotFound, found.length > 0 else { return nil }
            return found.location..<(found.location + found.length)
        }
    }

    /// Drops indentation so matches line up in the result list.
    private static func trimLeading(_ text: String, match: Range<Int>?) -> (text: String, match: Range<Int>?) {
        let ns = text as NSString
        var skip = 0
        while skip < ns.length, ns.character(at: skip) == 32 || ns.character(at: skip) == 9 { skip += 1 }
        if let match, match.lowerBound < skip { skip = match.lowerBound }
        // Keep long lines readable by starting shortly before the match.
        if let match, match.lowerBound - skip > 60 { skip = match.lowerBound - 40 }
        guard skip > 0 else { return (text, match) }
        let trimmed = ns.substring(from: skip)
        return (trimmed, match.map { ($0.lowerBound - skip)..<($0.upperBound - skip) })
    }

    func move(_ delta: Int) {
        guard !hits.isEmpty else { return }
        selected = min(hits.count - 1, max(0, selected + delta))
        loadPreview()
    }

    func select(_ index: Int) {
        guard index >= 0, index < hits.count else { return }
        selected = index
        loadPreview()
    }

    func activate() {
        guard let store, selected >= 0, selected < hits.count else { return }
        let hit = hits[selected]
        guard let project = store.project(hit.projectID) else { return }
        store.dismissPopup(restoreFocus: false)
        store.openFile(in: project, path: hit.path, line: hit.line)
        store.viewer.focusCanvas()
    }

    func attachPreview(_ container: CodeScrollContainer) {
        previewContainer = container
        container.canvas.codeFont = CodeFont.current(store?.settings ?? .shared)
        container.show(previewDocument, mode: .single, preserveScroll: false)
        positionPreview()
    }

    private func setPreview(_ doc: DiffDocument?) {
        previewDocument = doc
        if doc == nil { previewPath = ""; previewKey = "" }
        previewContainer?.show(doc, mode: .single, preserveScroll: false)
    }

    private func positionPreview() {
        guard let container = previewContainer, selected < hits.count, let doc = previewDocument, case .text = doc.content else { return }
        let hit = hits[selected]
        let line = max(0, min(hit.line - 1, doc.right.lines.count - 1))
        container.whenLaidOut { [weak container] in
            guard let container else { return }
            container.canvas.focusLine = (.right, line)
            container.scroll(toRow: line, fraction: 0.4, animated: false)
        }
        // Emphasise every occurrence in the preview using the same matcher as the result list.
        let highlighter = Self.matcher(pattern: query, options: options)
        var ranges: [Int: [Range<Int>]] = [:]
        let window = max(0, line - 200)...min(doc.right.lines.count - 1, line + 200)
        for index in window {
            if let range = highlighter(doc.right.lines[index], 0) { ranges[index] = [range] }
        }
        container.canvas.setHighlightedRanges([[:], ranges], navigation: [], current: -1)
    }

    func loadPreview() {
        guard let store, selected >= 0, selected < hits.count else { return }
        let hit = hits[selected]
        guard let project = store.project(hit.projectID) else { return }
        let key = hit.projectID.uuidString + hit.path
        previewPath = (store.projects.count > 1 && allProjects ? project.name + " › " : "") + hit.path
        if key == previewKey, previewDocument != nil {
            positionPreview()
            return
        }
        previewTask?.cancel()
        let request = DiffRequest(root: project.url, path: hit.path, oldPath: nil, kind: nil, source: .file)
        previewTask = Task { @MainActor [weak self] in
            let doc = await DiffLoader.load(request)
            guard let self, !Task.isCancelled else { return }
            self.previewKey = key
            self.previewDocument = doc
            self.previewContainer?.show(doc, mode: .single, preserveScroll: false)
            self.positionPreview()
        }
    }
}
