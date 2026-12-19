import Foundation
import Observation

@Observable
@MainActor
public final class FilesBrowserViewModel {
    public static let defaultPageLines = 200
    public static let maxPreviewWindowLines = 200

    public let threadID: String?
    public let client: any GoatCoreClientProtocol

    public var currentDirectoryPath: String = ""
    public var searchQuery: String = ""
    public var selectedFilePath: String?
    public private(set) var treeState: FilesBrowserLoadState = .idle
    public private(set) var previewState: FilePreviewLoadState = .idle
    public private(set) var searchResults: [FileSearchMatchItem] = []
    public private(set) var isSearching: Bool = false
    public private(set) var actionErrorMessage: String?

    private var treeGeneration: UInt64 = 0
    private var previewGeneration: UInt64 = 0
    private var searchGeneration: UInt64 = 0
    private var activePreviewRange: (path: String, startLine: Int, endLine: Int)?

    public init(threadID: String? = nil, client: any GoatCoreClientProtocol) {
        self.threadID = threadID
        self.client = client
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

    public func load() async {
        treeGeneration &+= 1
        let gen = treeGeneration
        let targetDir = currentDirectoryPath
        treeState = .loading
        actionErrorMessage = nil
        do {
            let next = try await client.loadFilesSnapshot(threadID: threadID, dirPath: targetDir)
            guard gen == treeGeneration else { return }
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
            let next = try await client.invalidateFilePath(threadID: threadID, path: targetDir)
            guard gen == treeGeneration else { return }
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
            let updated = try await client.setDirectoryExpanded(threadID: threadID, dirPath: targetDir, expanded: true)
            guard gen == treeGeneration else { return }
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
        if let validationError = WorkspacePathValidator.validateRelativePath(entry.path, allowEmpty: false) {
            actionErrorMessage = validationError
            return
        }
        treeGeneration &+= 1
        let gen = treeGeneration
        actionErrorMessage = nil
        do {
            let updated = try await client.setDirectoryExpanded(
                threadID: threadID,
                dirPath: entry.path,
                expanded: !entry.expanded
            )
            guard gen == treeGeneration else { return }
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

    /// Invalidates any in-flight search request and resets search results cleanly.
    public func clearSearchResults() {
        searchGeneration &+= 1
        searchResults = []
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
            let matches = try await client.searchFiles(threadID: threadID, query: trimmed, limit: 40)
            guard gen == searchGeneration, !Task.isCancelled else { return }
            searchResults = matches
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
}
