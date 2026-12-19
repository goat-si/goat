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

    public init(threadID: String? = nil, client: any GoatCoreClientProtocol) {
        self.threadID = threadID
        self.client = client
    }

    public var snapshot: FilesSnapshot? {
        if case .loaded(let snap) = treeState { return snap }
        return nil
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
        treeState = .loading
        actionErrorMessage = nil
        do {
            let next = try await client.loadFilesSnapshot(threadID: threadID, dirPath: currentDirectoryPath)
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
        actionErrorMessage = nil
        do {
            let next = try await client.invalidateFilePath(threadID: threadID, path: currentDirectoryPath)
            guard gen == treeGeneration else { return }
            treeState = .loaded(next)
            if let filePath = selectedFilePath {
                await openFilePreview(path: filePath)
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
            currentDirectoryPath = ""
            selectedFilePath = nil
            previewState = .idle
            await load()
            return
        }
        do {
            let updated = try await client.setDirectoryExpanded(threadID: threadID, dirPath: targetDir, expanded: true)
            currentDirectoryPath = targetDir
            selectedFilePath = nil
            previewState = .idle
            treeState = .loaded(updated)
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func toggleDirectory(_ entry: FileTreeEntryItem) async {
        guard entry.kind == .directory else { return }
        if let validationError = WorkspacePathValidator.validateRelativePath(entry.path, allowEmpty: false) {
            actionErrorMessage = validationError
            return
        }
        actionErrorMessage = nil
        do {
            let updated = try await client.setDirectoryExpanded(
                threadID: threadID,
                dirPath: entry.path,
                expanded: !entry.expanded
            )
            treeState = .loaded(updated)
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func openFilePreview(
        path: String,
        startLine: Int = 1,
        endLine: Int = FilesBrowserViewModel.defaultPageLines
    ) async {
        if let validationError = WorkspacePathValidator.validateRelativePath(path, allowEmpty: false) {
            previewState = .failed(validationError)
            actionErrorMessage = validationError
            return
        }
        previewGeneration &+= 1
        let gen = previewGeneration
        let clampedStart = max(1, startLine)
        let clampedEnd = min(max(clampedStart, endLine), clampedStart + Self.maxPreviewWindowLines - 1)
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

    public func closePreview() {
        selectedFilePath = nil
        previewState = .idle
    }

    public func updateSearchQuery(_ query: String) async {
        searchQuery = query
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            searchResults = []
            isSearching = false
            return
        }
        searchGeneration &+= 1
        let gen = searchGeneration
        isSearching = true
        actionErrorMessage = nil
        do {
            let matches = try await client.searchFiles(threadID: threadID, query: trimmed, limit: 40)
            guard gen == searchGeneration else { return }
            searchResults = matches
            isSearching = false
        } catch {
            guard gen == searchGeneration else { return }
            isSearching = false
            actionErrorMessage = error.localizedDescription
        }
    }
}
