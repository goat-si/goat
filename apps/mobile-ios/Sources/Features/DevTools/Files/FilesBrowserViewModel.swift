import Foundation
import Observation

@Observable
@MainActor
public final class FilesBrowserViewModel {
    public static let defaultPageLines = 200
    public static let maxPreviewWindowLines = 200

    /// What the screen browses: a thread's workspace, or a project folder (RN ProjectFiles, `LibraryTabScreen.tsx:560-565`).
    public let scope: FilesScope
    public var threadID: String? { scope.threadId }
    public let client: any GoatCoreClientProtocol
    public let context: GoatFilesContext?

    public var selectedDirectoryPath: String = ""
    /// The folder New folder made last; the navigator pane selects it (RN `useWorkspaceNewFolder.tsx:61-77`).
    public private(set) var lastCreatedFolder: String?
    public private(set) var canWriteFiles = false
    public private(set) var isCreatingFolder = false
    public private(set) var folderError: String?

    public var currentDirectoryPath: String = ""
    public var searchQuery: String = ""
    public private(set) var searchOpen = false
    public var selectedFilePath: String?
    public private(set) var treeState: FilesBrowserLoadState = .idle {
        didSet { followWorkspace() }
    }
    public private(set) var loadingDirectories: Set<String> = []
    public private(set) var previewState: FilePreviewLoadState = .idle
    public private(set) var searchResults: [FileSearchMatchItem] = []
    public private(set) var isSearching: Bool = false
    public private(set) var searchTruncated = false
    /// Names or contents. Changing it keeps the query.
    public var searchMode: FilesSearchMode = .names
    public let contentSearch: FilesContentSearchModel
    public private(set) var actionErrorMessage: String?
    var gitStatus = FilesGitStatus()
    /// Grows when files may have changed. The tree then reads its Git marks again.
    private(set) var gitStatusRequest = 0

    private var treeGeneration: UInt64 = 0
    private var previewGeneration: UInt64 = 0
    private var searchGeneration: UInt64 = 0
    private var activePreviewRange: (path: String, startLine: Int, endLine: Int)?
    @ObservationIgnored private let workspaceWatch = WorkspaceWatchTask()
    @ObservationIgnored let filesStore = RustFilesStoreBridge(
        maxPreviewBytes: 2 * 1024 * 1024,
        maxSliceLines: UInt32(FilesBrowserViewModel.maxPreviewWindowLines)
    )

    public init(threadID: String? = nil, client: any GoatCoreClientProtocol) {
        self.scope = .thread(threadID)
        self.client = client
        self.context = nil
        contentSearch = FilesContentSearchModel(scope: scope, client: client)
    }

    /// A directory opened as a file route keeps its screen's scope (RN `ThreadFilesRouteScreen.tsx:919`).
    public init(scope: FilesScope, client: any GoatCoreClientProtocol) {
        self.scope = scope
        self.client = client
        self.context = nil
        contentSearch = FilesContentSearchModel(scope: scope, client: client)
    }

    public init(context: GoatFilesContext, client: any GoatCoreClientProtocol) {
        self.scope = FilesScope(
            environmentId: context.environmentId,
            threadId: context.threadId,
            projectId: context.projectId,
            cwd: context.cwd
        )
        self.client = client
        self.context = context
        contentSearch = FilesContentSearchModel(scope: scope, client: client)
    }

    public var snapshot: FilesSnapshot? {
        if case .loaded(let snap) = treeState { return snap }
        return nil
    }

    public var loadedPreview: FilePreviewResult? {
        if case .loaded(let preview) = previewState { return preview }
        return nil
    }

    public var canLoadPreviousPreviewPage: Bool {
        guard let slice = loadedPreview?.slice else { return false }
        return slice.startLine > 1
    }

    public var canLoadNextPreviewPage: Bool {
        guard let slice = loadedPreview?.slice else { return false }
        return slice.hasMore
    }

    public var breadcrumbs: [FileBreadcrumbItem] {
        FileBreadcrumbItem.breadcrumbs(for: currentDirectoryPath)
    }

    /// Filters visible tree entries to the active breadcrumb directory subtree.
    public var scopedEntries: [FileTreeEntryItem] {
        guard let entries = snapshot?.visibleEntries else { return [] }
        guard !currentDirectoryPath.isEmpty else { return entries }
        let prefix = currentDirectoryPath + "/"
        return entries.filter { $0.path.hasPrefix(prefix) }
    }

    public var isSearchActive: Bool {
        !searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// RN `ThreadFilesHeaders.tsx`: project title, or cwd basename when no title was supplied.
    public var headerSubtitle: String? {
        if let name = context?.projectName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
            return name
        }
        if let cwd = (context?.cwd ?? scope.cwd)?.trimmingCharacters(in: .whitespacesAndNewlines), !cwd.isEmpty {
            let parts = cwd.replacingOccurrences(of: "\\", with: "/").split(separator: "/").map(String.init)
            return parts.last ?? cwd
        }
        return nil
    }

    public func load() async {
        treeGeneration &+= 1
        let gen = treeGeneration
        let targetDir = currentDirectoryPath
        treeState = .loading
        actionErrorMessage = nil
        do {
            let next = try await client.loadFilesSnapshot(scope: scope, dirPath: targetDir)
            guard gen == treeGeneration else { return }
            filesStore.syncSnapshot(next)
            treeState = .loaded(next)
            gitStatusRequest += 1
        } catch {
            guard gen == treeGeneration else { return }
            treeState = .failed(error.localizedDescription)
        }
    }

    public func refresh() async {
        treeGeneration &+= 1
        let gen = treeGeneration
        let targetDir = currentDirectoryPath
        actionErrorMessage = nil
        do {
            _ = filesStore.invalidatePath(targetDir)
            let next = try await client.invalidateFilePath(scope: scope, path: targetDir)
            guard gen == treeGeneration else { return }
            filesStore.syncSnapshot(next)
            treeState = .loaded(next)
            gitStatusRequest += 1
            if let filePath = selectedFilePath {
                if let range = activePreviewRange, range.path == filePath {
                    await openFilePreview(path: filePath, startLine: range.startLine, endLine: range.endLine)
                } else if let slice = loadedPreview?.slice {
                    await openFilePreview(path: filePath, startLine: slice.startLine, endLine: slice.endLine)
                } else {
                    await openFilePreview(path: filePath)
                }
            }
        } catch {
            guard gen == treeGeneration else { return }
            actionErrorMessage = error.localizedDescription
        }
    }

    public func navigateToDirectory(_ dirPath: String) async {
        if let validationError = WorkspacePathValidator.validateRelativePath(dirPath, allowEmpty: true) {
            actionErrorMessage = validationError
            return
        }
        let targetDir = dirPath
        actionErrorMessage = nil
        if targetDir.isEmpty {
            previewGeneration &+= 1
            activePreviewRange = nil
            currentDirectoryPath = ""
            selectedFilePath = nil
            previewState = .idle
            await load()
            return
        }
        treeGeneration &+= 1
        let gen = treeGeneration
        do {
            var updated: FilesSnapshot?
            var ancestor = ""
            for part in targetDir.split(separator: "/") {
                ancestor = ancestor.isEmpty ? String(part) : "\(ancestor)/\(part)"
                updated = try await client.setDirectoryExpanded(scope: scope, dirPath: ancestor, expanded: true)
            }
            guard gen == treeGeneration, let updated else { return }
            previewGeneration &+= 1
            activePreviewRange = nil
            currentDirectoryPath = targetDir
            selectedFilePath = nil
            previewState = .idle
            treeState = .loaded(updated)
            gitStatusRequest += 1
        } catch {
            guard gen == treeGeneration else { return }
            actionErrorMessage = error.localizedDescription
        }
    }

    public func toggleDirectory(_ entry: FileTreeEntryItem) async {
        guard entry.kind == .directory else { return }
        selectedDirectoryPath = entry.path
        if let validationError = WorkspacePathValidator.validateRelativePath(entry.path, allowEmpty: false) {
            actionErrorMessage = validationError
            return
        }
        treeGeneration &+= 1
        let gen = treeGeneration
        actionErrorMessage = nil
        let expanding = !entry.expanded
        if expanding { loadingDirectories.insert(entry.path) }
        defer { loadingDirectories.remove(entry.path) }
        do {
            let updated = try await client.setDirectoryExpanded(
                scope: scope,
                dirPath: entry.path,
                expanded: expanding
            )
            guard gen == treeGeneration else { return }
            _ = filesStore.setDirExpanded(dirPath: entry.path, expanded: expanding)
            filesStore.syncSnapshot(updated)
            treeState = .loaded(updated)
        } catch {
            guard gen == treeGeneration else { return }
            actionErrorMessage = error.localizedDescription
        }
    }

    public func openFilePreview(
        path: String,
        startLine: Int = 1,
        endLine: Int = FilesBrowserViewModel.defaultPageLines
    ) async {
        if let validationError = WorkspacePathValidator.validateRelativePath(path, allowEmpty: false) {
            previewGeneration &+= 1
            previewState = .failed(validationError)
            actionErrorMessage = validationError
            return
        }
        previewGeneration &+= 1
        let gen = previewGeneration
        let clampedStart = max(1, startLine)
        let clampedEnd = min(max(clampedStart, endLine), clampedStart + Self.maxPreviewWindowLines - 1)
        activePreviewRange = (path: path, startLine: clampedStart, endLine: clampedEnd)
        selectedFilePath = path
        previewState = .loading
        actionErrorMessage = nil
        do {
            let result = try await client.loadFilePreview(
                threadID: threadID,
                path: path,
                startLine: clampedStart,
                endLine: clampedEnd
            )
            guard gen == previewGeneration else { return }
            if let slice = result.slice, slice.startLine == 1, !slice.hasMore, !result.isBinaryBlocked {
                let text = slice.lines.map(\.text).joined(separator: "\n")
                _ = filesStore.cacheFilePreview(path: path, content: text, isBinary: false, totalBytes: result.meta.totalBytes)
            }
            previewState = .loaded(result)
        } catch {
            guard gen == previewGeneration else { return }
            previewState = .failed(error.localizedDescription)
        }
    }

    public func loadPreviousPreviewPage() async {
        guard let preview = loadedPreview, let slice = preview.slice, slice.startLine > 1 else { return }
        let prevStart = max(1, slice.startLine - Self.maxPreviewWindowLines)
        let prevEnd = prevStart + Self.maxPreviewWindowLines - 1
        await openFilePreview(path: preview.meta.path, startLine: prevStart, endLine: prevEnd)
    }

    public func loadNextPreviewPage() async {
        guard let preview = loadedPreview, let slice = preview.slice, slice.hasMore else { return }
        let nextStart = slice.endLine + 1
        let nextEnd = nextStart + Self.maxPreviewWindowLines - 1
        await openFilePreview(path: preview.meta.path, startLine: nextStart, endLine: nextEnd)
    }

    public func closePreview() {
        previewGeneration &+= 1
        activePreviewRange = nil
        selectedFilePath = nil
        previewState = .idle
    }

    public func toggleSearch() {
        searchOpen.toggle()
        if !searchOpen { searchQuery = ""; clearSearchResults() }
    }

    /// Invalidates any in-flight search request and resets search results cleanly.
    public func clearSearchResults() {
        searchGeneration &+= 1
        searchResults = []
        searchTruncated = false
        isSearching = false
        contentSearch.clear()
    }

    /// Executes search for `query` without mutating `searchQuery` (safe for SwiftUI `.task(id: searchQuery)`).
    public func executeSearch(for query: String) async {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            clearSearchResults()
            return
        }
        guard searchMode == .names else { return await contentSearch.search(trimmed) }
        searchGeneration &+= 1
        let gen = searchGeneration
        isSearching = true
        actionErrorMessage = nil
        do {
            let matches = try await client.searchFiles(scope: scope, query: trimmed, limit: 41)
            guard gen == searchGeneration, !Task.isCancelled else { return }
            searchTruncated = matches.count > 40
            searchResults = Array(matches.prefix(40))
            isSearching = false
        } catch {
            guard gen == searchGeneration, !Task.isCancelled else { return }
            searchResults = []
            isSearching = false
            actionErrorMessage = error.localizedDescription
        }
    }

    public func updateSearchQuery(_ query: String) async {
        searchQuery = query
        await executeSearch(for: query)
    }
    public func selectFile(_ path: String) {
        selectedFilePath = path
        selectedDirectoryPath = (path as NSString).deletingLastPathComponent
    }

    public func revealSearchDirectory(_ path: String) async {
        do {
            var ancestor = ""
            for part in path.split(separator: "/") {
                ancestor = ancestor.isEmpty ? String(part) : "\(ancestor)/\(part)"
                treeState = .loaded(try await client.setDirectoryExpanded(scope: scope, dirPath: ancestor, expanded: true))
            }
            selectedDirectoryPath = path
            searchQuery = ""
            clearSearchResults()
        } catch { actionErrorMessage = error.localizedDescription }
    }

    /// RN `useWorkspaceNewFolder.tsx:37,50-58`: only offer creation with write permission on a thread workspace.
    public func loadWriteCapability() async {
        guard let tid = scope.threadId?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty else {
            canWriteFiles = false
            return
        }
        do { canWriteFiles = try await client.canWriteFiles(scope: scope) }
        catch { canWriteFiles = false }
    }

    /// RN `useWorkspaceNewFolder.tsx:61-77`: refresh, open ancestors, then select.
    public func createFolder(_ rawPath: String, startPath: String = "") async -> Bool {
        await createFolder(rawPath, startPath: startPath) { [client, scope] path in
            try await client.createDirectory(scope: scope, path: path)
        }
    }

    public enum FolderSubmitResult: Equatable { case close, stay, created }

    /// The New folder sheet's keyboard Return (RN `NewFolderSheet.tsx:37-58`): an empty name closes the sheet,
    /// anything else goes through `createFolder`, which explains why it stays open.
    public func submitFolderName(_ typed: String, startPath: String) async -> FolderSubmitResult {
        guard !isCreatingFolder else { return .stay }
        if typed.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return .close }
        return await createFolder(typed, startPath: startPath) ? .created : .stay
    }

    /// RN `NewFolderSheet.tsx:37-60`: readiness, then the name problem, then the host's answer.
    func createFolder(_ rawPath: String, startPath: String = "", operation: (String) async throws -> Void) async -> Bool {
        guard !isCreatingFolder else { return false }
        guard NewFolderRules.nameReady(rawPath, startPath: startPath) else {
            let start = startPath.trimmingCharacters(in: .whitespacesAndNewlines)
            folderError = "Type the new folder's name after \(start)."
            return false
        }
        if let problem = NewFolderRules.nameProblem(rawPath) {
            folderError = problem
            return false
        }
        let path = NewFolderRules.normalizedPath(rawPath)
        isCreatingFolder = true
        folderError = nil
        defer { isCreatingFolder = false }
        do {
            try await operation(path)
        } catch {
            folderError = NewFolderRules.errorMessage(for: error)
            return false
        }
        selectedDirectoryPath = path
        lastCreatedFolder = path
        do {
            treeState = .loaded(try await client.invalidateFilePath(scope: scope, path: currentDirectoryPath))
            let parts = path.split(separator: "/")
            var parent = ""
            for part in parts.dropLast() {
                parent = parent.isEmpty ? String(part) : "\(parent)/\(part)"
                treeState = .loaded(try await client.setDirectoryExpanded(scope: scope, dirPath: parent, expanded: true))
            }
        } catch {
            treeState = .failed(error.localizedDescription)
        }
        return true
    }

    public func clearFolderError() { folderError = nil }

}

// MARK: - Live workspace changes (I-11, WEB/components/files/useDirectoryEntries.ts:322)

/// Watches folders of a Files scope on the machine that lists them.
public protocol GoatWorkspaceWatchClientProtocol: Sendable {
    /// Events for directories until the consumer stops. The watch follows the machine through reconnects.
    func watchWorkspace(scope: FilesScope, directories: [String]) -> AsyncStream<LiveWorkspaceSubscriptionEvent>
}

/// Owns the running watch, so it stops when the view model goes away.
@MainActor
private final class WorkspaceWatchTask {
    private(set) var directories: [String]?
    private var task: Task<Void, Never>?

    func replace(directories: [String], with task: Task<Void, Never>) {
        self.task?.cancel()
        self.directories = directories
        self.task = task
    }

    deinit { task?.cancel() }
}

/// One watch across reconnects. The host forgets subscriptions with their socket, so a new socket gets a new one.
private final class WorkspaceWatchSession: @unchecked Sendable {
    private let lock = NSLock()
    private weak var client: LiveGoatCoreClient?
    private let scope: FilesScope
    private let directories: [String]
    private let continuation: AsyncStream<LiveWorkspaceSubscriptionEvent>.Continuation
    private var socketID: String?
    private var environmentID: String?
    private var pump: Task<Void, Never>?
    private var observer: (any NSObjectProtocol)?
    private var isStopped = false

    init(
        client: LiveGoatCoreClient, scope: FilesScope, directories: [String],
        continuation: AsyncStream<LiveWorkspaceSubscriptionEvent>.Continuation
    ) {
        self.client = client
        self.scope = scope
        self.directories = directories
        self.continuation = continuation
    }

    func start() {
        let token = NotificationCenter.default.addObserver(
            forName: .goatLiveWorkspaceDidChange, object: nil, queue: nil
        ) { [weak self] _ in self?.follow() }
        lock.withLock { observer = token }
        follow()
    }

    func stop() {
        let (token, running): ((any NSObjectProtocol)?, Task<Void, Never>?) = lock.withLock {
            isStopped = true
            defer { observer = nil; pump = nil }
            return (observer, pump)
        }
        if let token { NotificationCenter.default.removeObserver(token) }
        running?.cancel()
    }

    /// Subscribes when the machine's socket is new. Called for every workspace notification, so it returns early.
    private func follow() {
        guard let client, !isFollowing(client), let target = client.workspaceWatchTarget(scope),
              let attached = try? client.requireAttachedSocket(for: target.environmentID) else { return }
        let previous: Task<Void, Never>?? = lock.withLock {
            guard !isStopped, socketID != attached else { return nil }
            socketID = attached
            environmentID = target.environmentID
            return .some(pump)
        }
        guard let previous else { return }
        previous?.cancel()
        let events = client.workspaceWatchStream(target, directories: directories)
        let task = Task { [weak self, continuation] in
            for await event in events { continuation.yield(event) }
            if !Task.isCancelled { self?.forget(socketID: attached) }
        }
        let keep = lock.withLock {
            guard !isStopped, socketID == attached else { return false }
            pump = task
            return true
        }
        if !keep { task.cancel() }
    }

    /// The cheap answer for almost every notification: the watch already runs on the machine's current socket.
    private func isFollowing(_ client: LiveGoatCoreClient) -> Bool {
        let (socket, environment, stopped) = lock.withLock { (socketID, environmentID, isStopped) }
        if stopped { return true }
        guard let socket, let environment else { return false }
        return (try? client.requireAttachedSocket(for: environment)) == socket
    }

    /// The subscription ended by itself, so the next notification may try this socket again.
    private func forget(socketID ended: String) {
        lock.withLock { if socketID == ended { socketID = nil } }
    }
}

extension LiveGoatCoreClient: GoatWorkspaceWatchClientProtocol {
    /// The host refuses more folders than this in one subscription.
    static let maxWatchedDirectories = 1024

    struct WorkspaceWatchTarget: Sendable {
        let environmentID: String
        let cwd: String
        let threadID: String?
        let machine: RemoteMachineWireTarget?
    }

    public func watchWorkspace(scope: FilesScope, directories: [String]) -> AsyncStream<LiveWorkspaceSubscriptionEvent> {
        AsyncStream { continuation in
            let session = WorkspaceWatchSession(
                client: self, scope: scope, directories: directories, continuation: continuation
            )
            continuation.onTermination = { _ in session.stop() }
            session.start()
        }
    }

    /// The folder and machine the Files listing reads. Nil while the thread's folder is not known yet.
    func workspaceWatchTarget(_ scope: FilesScope) -> WorkspaceWatchTarget? {
        let explicitEnv = scope.environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        let thread = scope.threadId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let environmentID: String
        var threadID: String?
        var machine: RemoteMachineWireTarget?
        if !thread.isEmpty {
            guard let route = try? resolveDevSurfaceThreadRoute(
                scopedOrRawThreadID: thread, explicitEnvironmentID: explicitEnv
            ) else { return nil }
            environmentID = route.transportEnvID
            threadID = route.rawThreadID.isEmpty ? nil : route.rawThreadID
            machine = route.remoteMachine
        } else if let remote = TerminalLauncherLogic.parseRemoteMachineKey(explicitEnv) {
            environmentID = remote.environmentId
            let peer = frames.catalog.fleetPeer(nodeID: remote.nodeId, connectedTransports: Set(connectedEnvironmentIDs()))
            machine = RemoteMachineWireTarget(nodeID: remote.nodeId, name: peer?.label ?? remote.nodeId)
        } else {
            guard let resolved = try? resolveEnvironmentID(explicit: explicitEnv.isEmpty ? nil : explicitEnv) else { return nil }
            environmentID = resolved
        }
        let logicalEnv = machine?.nodeID ?? environmentID
        let threadRoots: [String?] = threadID.map { raw in
            [
                frames.threadCardMetadata(
                    environmentID: environmentID, rawThreadID: raw, remoteMachineNodeID: machine?.nodeID
                )?.workspaceRoot,
                frames.liveThreads().first {
                    $0.id == HostScopedThreadID.format(environmentID: logicalEnv, threadID: raw)
                }?.projectWorkspaceRoot,
            ]
        } ?? []
        let projectRoot = scope.projectId.flatMap { id in
            frames.catalog.liveProjects(environmentID: logicalEnv).first { $0.id == id }?.workspaceRoot
        }
        let cwd = ([scope.cwd] + threadRoots + [projectRoot]).lazy
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty }
        // The host refuses a relative folder. "." is the listing's own way of saying "unknown".
        guard let cwd, cwd.hasPrefix("/") || cwd.dropFirst().hasPrefix(":") || cwd.hasPrefix("\\\\") else { return nil }
        return WorkspaceWatchTarget(environmentID: environmentID, cwd: cwd, threadID: threadID, machine: machine)
    }

    func workspaceWatchStream(
        _ target: WorkspaceWatchTarget, directories: [String]
    ) -> AsyncStream<LiveWorkspaceSubscriptionEvent> {
        var fields: [String: Any] = [
            "cwd": target.cwd, "directories": Array(directories.prefix(Self.maxWatchedDirectories)),
        ]
        if let threadID = target.threadID { fields["threadId"] = threadID }
        if let machine = target.machine { fields["machine"] = machine.wireObject }
        return openLiveSubscriptionStream(
            environmentID: target.environmentID, subscribeType: "subscribe_workspace", subIDPrefix: "sub-files",
            extraFields: fields, acceptedFrameTypes: ["workspace_watching", "workspace_changed"]
        ) { environmentID, subID, frameType, root, _ in
            let directories = (root["directories"] as? [String]) ?? []
            if frameType == "workspace_watching" {
                return .watching(
                    environmentID: environmentID, subID: subID, directories: directories,
                    failed: (root["failed"] as? [String]) ?? []
                )
            }
            return .changed(
                environmentID: environmentID, subID: subID, directories: directories,
                overflow: (root["overflow"] as? Bool) ?? false
            )
        }
    }
}

extension CutoverGatedGoatCoreClient: GoatWorkspaceWatchClientProtocol {
    public func watchWorkspace(scope: FilesScope, directories: [String]) -> AsyncStream<LiveWorkspaceSubscriptionEvent> {
        (underlying as? any GoatWorkspaceWatchClientProtocol)?.watchWorkspace(scope: scope, directories: directories)
            ?? AsyncStream { $0.finish() }
    }
}

extension DeferredLiveGoatCoreClient: GoatWorkspaceWatchClientProtocol {
    func watchWorkspace(scope: FilesScope, directories: [String]) -> AsyncStream<LiveWorkspaceSubscriptionEvent> {
        (resolveForPenPairing() as? any GoatWorkspaceWatchClientProtocol)?.watchWorkspace(scope: scope, directories: directories)
            ?? AsyncStream { $0.finish() }
    }
}

extension FilesBrowserViewModel {
    /// The folders whose rows are on screen: the listed one and every expanded one, nearest the root first.
    static func watchedDirectories(listed: String, snapshot: FilesSnapshot) -> [String] {
        let expanded = snapshot.visibleEntries.filter { $0.kind == .directory && $0.expanded }.map(\.path)
        return Set(expanded + ["", listed]).sorted { ($0.count, $0) < ($1.count, $1) }
    }

    /// Follows the folders on screen. Runs after every tree change and does nothing while they stay the same.
    private func followWorkspace() {
        guard case .loaded(let snapshot) = treeState,
              let watcher = client as? any GoatWorkspaceWatchClientProtocol else { return }
        let directories = Self.watchedDirectories(listed: currentDirectoryPath, snapshot: snapshot)
        guard directories != workspaceWatch.directories else { return }
        let events = watcher.watchWorkspace(scope: scope, directories: directories)
        workspaceWatch.replace(directories: directories, with: Task { [weak self] in
            for await event in events {
                guard let self, !Task.isCancelled else { return }
                await self.receive(event, watching: directories)
            }
        })
    }

    private func receive(_ event: LiveWorkspaceSubscriptionEvent, watching: [String]) async {
        switch event {
        case .watching(_, _, let directories, _):
            // Something may have changed between the listing and the start of the watch.
            await reread(directories.isEmpty ? watching : directories)
        case .changed(_, _, let directories, let overflow):
            await reread(overflow ? watching : directories)
        }
        gitStatusRequest += 1
    }

    /// Reads folders again without a loading state. Parents come first, so a removed folder leaves with its row.
    private func reread(_ directories: [String]) async {
        for directory in directories.sorted(by: { ($0.count, $0) < ($1.count, $1) }) {
            let listed = currentDirectoryPath
            guard !Task.isCancelled, isOnScreen(directory) else { continue }
            do {
                _ = filesStore.invalidatePath(directory)
                let next = try await client.invalidateFilePath(scope: scope, path: directory)
                // The client answers with the whole tree it knows, so the newest answer is always right.
                guard !Task.isCancelled, listed == currentDirectoryPath, case .loaded = treeState else { return }
                filesStore.syncSnapshot(next)
                treeState = .loaded(next)
            } catch {
                guard !Task.isCancelled, isOnScreen(directory) else { continue }
                actionErrorMessage = error.localizedDescription
            }
        }
    }

    private func isOnScreen(_ directory: String) -> Bool {
        guard case .loaded(let snapshot) = treeState else { return false }
        return Self.watchedDirectories(listed: currentDirectoryPath, snapshot: snapshot).contains(directory)
    }
}
