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
    public private(set) var treeState: FilesBrowserLoadState = .idle
    public private(set) var loadingDirectories: Set<String> = []
    public private(set) var previewState: FilePreviewLoadState = .idle
    public private(set) var searchResults: [FileSearchMatchItem] = []
    public private(set) var isSearching: Bool = false
    public private(set) var searchTruncated = false
    public private(set) var actionErrorMessage: String?

    private var treeGeneration: UInt64 = 0
    private var previewGeneration: UInt64 = 0
    private var searchGeneration: UInt64 = 0
    private var activePreviewRange: (path: String, startLine: Int, endLine: Int)?
    @ObservationIgnored let filesStore = RustFilesStoreBridge(
        maxPreviewBytes: 2 * 1024 * 1024,
        maxSliceLines: UInt32(FilesBrowserViewModel.maxPreviewWindowLines)
    )

    public init(threadID: String? = nil, client: any GoatCoreClientProtocol) {
        self.scope = .thread(threadID)
        self.client = client
        self.context = nil
    }

    /// A directory opened as a file route keeps its screen's scope (RN `ThreadFilesRouteScreen.tsx:919`).
    public init(scope: FilesScope, client: any GoatCoreClientProtocol) {
        self.scope = scope
        self.client = client
        self.context = nil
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
    }

    /// Executes search for `query` without mutating `searchQuery` (safe for SwiftUI `.task(id: searchQuery)`).
    public func executeSearch(for query: String) async {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            clearSearchResults()
            return
        }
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
