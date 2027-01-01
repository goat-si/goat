import Foundation
import Observation

/// An open New folder sheet keeps the folder it was opened for; each opening has its own number
/// (RN use-browse-new-folder.tsx:34-42).
public struct ProjectNewFolderDraft: Sendable, Equatable, Identifiable {
    public var initialName: String
    public var parentPath: String
    public var generation: Int
    public var id: Int { generation }
}

/// Folder browsing for the Local folder and Clone destination screens. RN FolderBrowser
/// (AddProjectScreen.tsx:546-680), useBrowsePathInput (use-browse-path-input.ts) and useBrowseNewFolder.
@Observable
@MainActor
public final class ProjectFolderBrowserViewModel {
    /// nil until the trunk keeper wires the host client; the browser then shows RN's refusal, never a fake listing.
    public let client: (any ProjectFolderBrowsingClient)?
    public let environmentID: String
    public let isWindows: Bool
    /// The connection's filesystem:read scope (RN resolveFilesystemReadAccess).
    public let canReadFiles: Bool
    /// The connection's filesystem:write scope (RN useEnvironmentScope(AuthFilesystemWriteScope)).
    public let canWriteFiles: Bool
    public let isConnected: Bool
    /// The clone's own folder kept at the end of the destination (RN pinnedDirectoryName); empty for Local folder.
    public let pinnedDirectoryName: String
    public let cloning: Bool

    public private(set) var listing: ProjectFolderListing?
    public private(set) var listedDirectory: String?
    public private(set) var isLoading = false
    public private(set) var browseNotice: String?
    public private(set) var browseErrorMessage: String?
    public private(set) var newFolderDraft: ProjectNewFolderDraft?
    public private(set) var newFolderError: String?
    public private(set) var isCreatingFolder = false

    private var browseGeneration = 0
    private var navigationGeneration = 0
    private var openings = 0

    public init(
        client: (any ProjectFolderBrowsingClient)?,
        environmentID: String,
        isWindows: Bool,
        canReadFiles: Bool,
        canWriteFiles: Bool,
        isConnected: Bool,
        pinnedDirectoryName: String,
        cloning: Bool
    ) {
        self.client = client
        self.environmentID = environmentID
        self.isWindows = isWindows
        self.canReadFiles = canReadFiles
        self.canWriteFiles = canWriteFiles
        self.isConnected = isConnected
        self.pinnedDirectoryName = pinnedDirectoryName
        self.cloning = cloning
    }

    private var canRead: Bool { client != nil && canReadFiles && isConnected }

    /// RN AddProjectScreen.tsx:597-599 with resolveFilesystemReadAccess (client-runtime state/filesystem.ts:23-51).
    public var accessError: String? {
        if !isConnected { return ProjectFolderCopy.notConnected }
        if client == nil || !canReadFiles { return ProjectFolderCopy.cannotBrowse }
        return nil
    }

    public func browsePath(_ pathInput: String) -> ProjectFolderBrowsePath {
        projectFolderBrowsePath(pathInput, isWindows: isWindows)
    }

    /// Lists the directory the path names (RN filesystemEnvironment.browse({ partialPath: directoryPath })).
    public func load(pathInput: String) async {
        let directory = browsePath(pathInput).directoryPath
        guard canRead, let client, !directory.isEmpty else {
            browseGeneration += 1
            listing = nil
            listedDirectory = nil
            browseNotice = nil
            browseErrorMessage = nil
            isLoading = false
            return
        }
        if listedDirectory == directory, listing != nil { return }
        browseGeneration += 1
        let generation = browseGeneration
        isLoading = true
        browseNotice = nil
        browseErrorMessage = nil
        do {
            let result = try await client.browse(environmentID: environmentID, partialPath: directory)
            guard generation == browseGeneration else { return }
            listing = result
            listedDirectory = directory
        } catch {
            guard generation == browseGeneration else { return }
            listing = nil
            listedDirectory = nil
            // RN AddProjectScreen.tsx:600-611: a missing clone parent is a notice, anything else an error banner.
            if isMissingCloneParentBrowseFailure(cloning: cloning, failure: error) {
                browseNotice = ProjectFolderCopy.missingCloneParent
            } else {
                browseErrorMessage = (error as? ProjectFolderBrowseFailure)?.message ?? error.localizedDescription
            }
        }
        isLoading = false
    }

    /// The listed folders matching the typed leaf; the pinned clone name filters nothing (RN :578-586).
    public func visibleEntries(pathInput: String) -> [ProjectFolderBrowseEntry] {
        let path = browsePath(pathInput)
        guard let listing, listedDirectory == path.directoryPath else { return [] }
        return filterProjectFolderEntries(listing.entries, query: browseFilterQuery(path))
    }

    private func browseFilterQuery(_ path: ProjectFolderBrowsePath) -> String {
        let pinnedMatches = isWindows
            ? path.filterQuery.lowercased() == pinnedDirectoryName.lowercased()
            : path.filterQuery == pinnedDirectoryName
        return pinnedMatches ? "" : path.filterQuery
    }

    /// RN useBrowsePathInput.navigateToBrowsePath (use-browse-path-input.ts:70-105): the next path, or nil when typing
    /// or a newer navigation superseded this one.
    public func navigate(browseDirectoryPath: String, selectedDirectoryName: String?) async -> String? {
        let selectedDirectoryPath = selectedDirectoryName.map { appendFolderBrowsePathSegment(browseDirectoryPath, $0) }
            ?? browseDirectoryPath
        let nextPath: String
        if !pinnedDirectoryName.isEmpty, let selectedDirectoryName {
            nextPath = projectCloneDestinationBrowsePath(
                browseDirectoryPath: browseDirectoryPath,
                selectedDirectoryName: selectedDirectoryName,
                cloneDirectoryName: pinnedDirectoryName,
                caseSensitive: !isWindows
            )
        } else {
            nextPath = projectCloneDestinationPath(selectedDirectoryPath, pinnedDirectoryName)
        }
        navigationGeneration += 1
        let generation = navigationGeneration
        if canRead, let client {
            let preloaded = try? await client.browse(environmentID: environmentID, partialPath: selectedDirectoryPath)
            guard generation == navigationGeneration else { return nil }
            if let preloaded {
                browseGeneration += 1
                listing = preloaded
                listedDirectory = selectedDirectoryPath
                browseNotice = nil
                browseErrorMessage = nil
            }
        }
        guard generation == navigationGeneration else { return nil }
        return nextPath
    }

    /// Typing a path cancels a pending browse navigation (RN setPathInput, use-browse-path-input.ts:64-68).
    public func invalidateNavigation() {
        navigationGeneration += 1
    }

    /// RN use-browse-new-folder.tsx:49-55: offered once the folder is listed and the connection can write.
    public func canOpenNewFolder(pathInput: String) -> Bool {
        let path = browsePath(pathInput)
        return canWriteFiles && canRead && path.isBrowsing && !path.directoryPath.isEmpty
            && listing != nil && listedDirectory == path.directoryPath
    }

    public func openNewFolder(pathInput: String) {
        guard canOpenNewFolder(pathInput: pathInput) else { return }
        let path = browsePath(pathInput)
        openings += 1
        newFolderError = nil
        newFolderDraft = ProjectNewFolderDraft(
            initialName: projectNewFolderInitialName(
                typed: browseFilterQuery(path),
                existingNames: listing?.entries.map(\.name) ?? [],
                caseInsensitive: isWindows
            ),
            parentPath: path.directoryPath,
            generation: openings
        )
    }

    public func closeNewFolder() {
        newFolderDraft = nil
        newFolderError = nil
        isCreatingFolder = false
    }

    /// RN NewFolderSheet submit + useBrowseNewFolder.submit: the next path after entering the new folder, or nil.
    public func submitNewFolder(name: String) async -> String? {
        guard let draft = newFolderDraft, !isCreatingFolder else { return nil }
        let folder = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if folder.isEmpty {
            closeNewFolder()
            return nil
        }
        if let problem = projectNewFolderNameProblem(folder) {
            newFolderError = problem
            return nil
        }
        guard let client else {
            newFolderError = ProjectFolderCopy.couldNotCreate
            return nil
        }
        isCreatingFolder = true
        newFolderError = nil
        let createdName: String
        do {
            createdName = try await client.createFolder(environmentID: environmentID, parentPath: draft.parentPath, name: folder)
        } catch {
            if newFolderDraft?.generation == draft.generation {
                isCreatingFolder = false
                newFolderError = projectNewFolderErrorMessage(error)
            }
            return nil
        }
        // An answer for a dismissed sheet never closes a newer one (use-browse-new-folder.tsx:61) and never moves the path,
        // because the person may have chosen another folder since.
        guard newFolderDraft?.generation == draft.generation else { return nil }
        // The sheet stays until the new path is ready, so nobody uses the old one behind it.
        let next = await navigate(browseDirectoryPath: draft.parentPath, selectedDirectoryName: createdName)
        guard newFolderDraft?.generation == draft.generation else { return nil }
        closeNewFolder()
        return next
    }

    /// RN resolveHomePath (use-browse-path-input.ts:115-131): \`~\` paths expand through the host's home listing.
    public func resolveHomePath(_ path: String) async -> String {
        guard path.range(of: #"^~(?:[\\/]|$)"#, options: .regularExpression) != nil, canRead, let client,
              let home = try? await client.browse(environmentID: environmentID, partialPath: "~") else {
            return path
        }
        let base = home.parentPath.replacingOccurrences(of: #"[\\/]+$"#, with: "", options: .regularExpression)
        return base + String(path.dropFirst())
    }
}

