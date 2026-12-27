import Foundation
import Observation

/// Chooses a folder of a computer for a new thread. The field holds a name, which filters the folder that is shown, or a path, which
/// lists what the computer has there. The answer is always a path the computer opened just before.
@Observable
@MainActor
final class NewTaskFolderBrowserModel: Identifiable {
    struct Place: Equatable, Identifiable, Sendable {
        let path: String
        let name: String
        var id: String { path }

        init(path: String, name: String? = nil) {
            self.path = path
            self.name = name ?? newTaskFolderStartLocationTitle(path: path)
        }
    }

    enum Problem: Equatable, Sendable {
        case missing(String), unreadable, offline, notAbsolute
        /// The computer made no folder; the reason is its own (`create_directory`).
        case notCreated(String)
    }

    /// The folders at the path in the field.
    private struct Matches { let directory: String; let listing: ProjectFolderListing }

    let environmentID: String
    let machine: String
    /// False when the computer does not show its folders to this phone. Then only a full path can be typed.
    private(set) var isListed: Bool
    var query = "" { didSet { if query != oldValue { queryChanged() } } }
    /// The folder that is open. Its path is the computer's own.
    private(set) var current: ProjectFolderListing?
    private(set) var problem: Problem?
    private(set) var isConfirming = false
    private(set) var isCreating = false
    private(set) var isOpening = false
    private(set) var isLookingUp = false

    private var matches: Matches?
    private var home: String?
    @ObservationIgnored private let client: any ProjectFolderBrowsingClient
    @ObservationIgnored private let debounce: Duration
    @ObservationIgnored private var openings = 0
    /// The search for the typed path. Tests wait for it.
    @ObservationIgnored private(set) var lookup: Task<Void, Never>?

    init(
        client: any ProjectFolderBrowsingClient, environmentID: String, machine: String, isListed: Bool = true, debounce: Duration = .milliseconds(200)
    ) {
        self.client = client
        self.environmentID = environmentID
        self.machine = machine
        self.isListed = isListed
        self.debounce = debounce
    }

    // MARK: - What is shown

    private var text: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// The path in the field, or nil while it holds a name. `a/b` is a path inside the open folder.
    var typedPath: String? {
        let text = text
        if text == "~" || text.hasPrefix("~/") || text.hasPrefix("~\\") || text.hasPrefix("/") || isWindowsAbsolutePath(text) { return text }
        guard let folder = current?.parentPath, text.contains("/") || text.contains(folderPreferredSeparator(folder)) else { return nil }
        return folderEnsureDirectoryPath(folder) + text
    }

    private var typedDirectory: String? { typedPath.map { $0 == "~" ? "~/" : folderBrowseDirectoryPath($0) } }
    private var typedName: String { typedPath.map { $0 == "~" ? "" : folderBrowseLeafSegment($0) } ?? text }
    private var typedListing: ProjectFolderListing? { matches.flatMap { $0.directory == typedDirectory ? $0.listing : nil } }
    private var shownListing: ProjectFolderListing? { typedPath == nil ? current : typedListing }

    /// Why the list has no folders. Nil when it has some, or when the message above it says enough.
    enum Absence: Equatable { case loading, notReached, noMatch(String), empty }

    var absence: Absence? {
        guard folders.isEmpty else { return nil }
        if isLoading { return .loading }
        if problem == .offline || problem == .unreadable { return .notReached }
        if case .missing = problem { return nil }
        guard shownListing != nil else { return nil }
        return typedName.isEmpty ? .empty : .noMatch(typedName)
    }

    var folders: [ProjectFolderBrowseEntry] {
        guard let shownListing else { return [] }
        return filterProjectFolderEntries(shownListing.entries, query: typedName)
    }

    var isLoading: Bool { isOpening || isLookingUp }

    /// The way from the home folder, or from the root, to the folder that is shown.
    var crumbs: [Place] {
        guard let path = (typedListing ?? current)?.parentPath, let parts = splitAbsolutePath(path) else { return [] }
        var places = [Place(path: parts.root, name: parts.root)]
        for index in parts.segments.indices {
            let path = parts.root + parts.segments[...index].joined(separator: parts.separator)
            places.append(Place(path: path, name: parts.segments[index]))
        }
        guard let home, let start = places.firstIndex(where: { $0.path == home }) else { return places }
        return [Place(path: home, name: "~")] + places[(start + 1)...]
    }

    /// The parent of the open folder. Hidden while a path is typed, because the list shows another folder then.
    var parent: String? { typedPath == nil ? current.flatMap { folderBrowseParentPath($0.parentPath) } : nil }

    /// Where the thread starts when the person taps Start here.
    var place: Place? {
        guard let typedPath else { return current.map { Place(path: $0.parentPath) } }
        if let typedListing {
            if typedName.isEmpty { return Place(path: typedListing.parentPath) }
            if let entry = Self.entry(named: typedName, in: typedListing.entries) { return Place(path: entry.fullPath, name: entry.name) }
        }
        return Place(path: typedPath)
    }

    /// The folder with this name, whatever its case is, unless two differ only in that.
    nonisolated static func entry(named name: String, in entries: [ProjectFolderBrowseEntry]) -> ProjectFolderBrowseEntry? {
        if let exact = entries.first(where: { $0.name == name }) { return exact }
        let similar = entries.filter { $0.name.compare(name, options: .caseInsensitive) == .orderedSame }
        return similar.count == 1 ? similar[0] : nil
    }

    // MARK: - Moving around

    /// Opens the home folder.
    func start() async {
        guard isListed, current == nil, !isOpening else { return }
        await open("~")
    }

    func open(_ path: String) async {
        guard !isConfirming else { return }
        openings += 1
        let opening = openings, asked = query
        lookup?.cancel()
        isLookingUp = false
        isOpening = true
        problem = nil
        defer { if opening == openings { isOpening = false } }
        do {
            let listing = try await client.browse(environmentID: environmentID, partialPath: folderEnsureDirectoryPath(path))
            guard opening == openings else { return }
            guard splitAbsolutePath(listing.parentPath) != nil else { return problem = .unreadable }
            current = listing
            if path == "~" { home = listing.parentPath }
            // What was typed while the folder opened stays.
            if query == asked { query = "" }
        } catch {
            guard opening == openings else { return }
            failed(error, at: path)
        }
    }

    /// Asks again for what the field holds, or for the open folder.
    func tryAgain() async {
        guard typedPath != nil else { return await open(current?.parentPath ?? "~") }
        queryChanged()
        await lookup?.value
    }

    /// Puts the path of the open folder in the field.
    func editPath() {
        guard let current, !isConfirming else { return }
        query = folderEnsureDirectoryPath(current.parentPath)
    }

    /// Return opens the typed path, or the one folder the name can only mean.
    func submit() async {
        guard isListed else { return }
        if typedPath != nil {
            if let place { await open(place.path) }
        } else if !text.isEmpty, let entry = Self.entry(named: text, in: folders) ?? (folders.count == 1 ? folders[0] : nil) {
            await open(entry.fullPath)
        }
    }

    private func queryChanged() {
        problem = nil
        lookup?.cancel()
        isLookingUp = false
        guard isListed, let directory = typedDirectory, matches?.directory != directory else { return }
        isLookingUp = true
        lookup = Task { [weak self, debounce] in
            guard (try? await Task.sleep(for: debounce)) != nil else { return }
            await self?.lookUp(directory)
        }
    }

    private func lookUp(_ directory: String) async {
        let answer: Result<ProjectFolderListing, any Error>
        do { answer = .success(try await client.browse(environmentID: environmentID, partialPath: directory)) } catch { answer = .failure(error) }
        guard !Task.isCancelled, directory == typedDirectory else { return }
        isLookingUp = false
        switch answer {
        case .success(let listing): matches = Matches(directory: directory, listing: listing)
        case .failure(let error): failed(error, at: normalizeProjectPathForDispatch(directory))
        }
    }

    // MARK: - Start here

    /// The full path to start in, opened once more so a folder that is gone is noticed here and not after Send. Nil leaves the
    /// problem on the screen.
    func confirm() async -> String? {
        guard !isConfirming else { return nil }
        guard let place else { problem = .notAbsolute; return nil }
        guard isListed else { return unlistedPath(place.path) }
        lookup?.cancel()
        isLookingUp = false
        isConfirming = true
        problem = nil
        defer { isConfirming = false }
        do {
            let listing = try await client.browse(environmentID: environmentID, partialPath: folderEnsureDirectoryPath(place.path))
            guard splitAbsolutePath(listing.parentPath) != nil else { problem = .unreadable; return nil }
            return await namedAsOnDisk(normalizeProjectPathForDispatch(listing.parentPath))
        } catch {
            failed(error, at: place.path)
            return nil
        }
    }

    private func unlistedPath(_ typed: String) -> String? {
        guard case .success(let path) = normalizeNewTaskStartFolderPath(typed) else { problem = .notAbsolute; return nil }
        return path
    }

    /// macOS opens `~/developer` when the folder is called `Developer`. Threads are grouped by path, so each part takes the name its
    /// parent lists. A part that is not listed stays as it was typed.
    private func namedAsOnDisk(_ path: String) async -> String {
        // A backslash can be part of a name on a Mac, and it would be taken for a separator here.
        guard let parts = splitAbsolutePath(path), !(path.hasPrefix("/") && path.contains("\\")) else { return path }
        var names = parts.segments
        await withTaskGroup(of: (Int, String?).self) { group in
            for (index, name) in parts.segments.enumerated() {
                let asked = parts.root + parts.segments[...index].joined(separator: parts.separator)
                group.addTask { [client, environmentID] in
                    let listing = try? await client.browse(environmentID: environmentID, partialPath: asked)
                    return (index, listing.flatMap { Self.entry(named: name, in: $0.entries)?.name })
                }
            }
            for await (index, name) in group { if let name { names[index] = name } }
        }
        guard names != parts.segments else { return path }
        // Where case matters, `app` and `App` are two folders, and the one that was opened is right.
        let otherCase = String(path.map { $0.isUppercase ? Character($0.lowercased()) : Character($0.uppercased().count == 1 ? $0.uppercased() : String($0)) })
        let ignoresCase = (try? await client.browse(environmentID: environmentID, partialPath: folderEnsureDirectoryPath(otherCase))) != nil
        return ignoresCase ? parts.root + names.joined(separator: parts.separator) : path
    }

    // MARK: - New folder

    var canCreateFolder: Bool { isListed && typedPath == nil && current != nil && !isCreating && !isConfirming }

    /// The name in the field, when no folder has it yet.
    var suggestedFolderName: String {
        projectNewFolderInitialName(typed: text, existingNames: current?.entries.map(\.name) ?? [], caseInsensitive: true)
    }

    /// Makes a folder in the open one and opens it.
    func createFolder(named typed: String) async {
        let name = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        guard canCreateFolder, !name.isEmpty, let folder = current?.parentPath else { return }
        guard projectNewFolderNameProblem(name) == nil else { return problem = .notCreated("invalid_name") }
        isCreating = true
        problem = nil
        let opening = openings
        defer { isCreating = false }
        do {
            let created = try await client.createFolder(environmentID: environmentID, parentPath: folder, name: name)
            guard opening == openings else { return }
            await open(folderEnsureDirectoryPath(folder) + created)
        } catch {
            guard opening == openings else { return }
            problem = .notCreated((error as? ProjectFolderHostRefusal)?.reason ?? "")
        }
    }

    // MARK: - Problems

    private func failed(_ error: any Error, at path: String) {
        guard !(error is CancellationError) else { return }
        if case GoatCoreError.environmentOffline = error { return problem = .offline }
        guard let refusal = error as? ProjectFolderBrowseFailure else { return problem = .unreadable }
        if refusal.pathMissing { return problem = .missing(path) }
        if refusal.isRefusal { return isListed = false }
        switch refusal.failure {
        case "windows_path_unsupported", "current_project_required": problem = .notAbsolute
        default: problem = .unreadable
        }
    }
}
