import Foundation

// Folder browsing for Add project. RN sources (pinned e9ddb6dbec):
// apps/mobile/src/features/projects/AddProjectScreen.tsx:546-680 (FolderBrowser), use-browse-path-input.ts,
// use-browse-new-folder.tsx, components/NewFolderSheet.tsx, lib/newFolder.ts,
// packages/client-runtime/src/state/filesystem.ts:53-70, operations/projects.ts:216-339,
// packages/goat2-client/src/shared/projectPaths.ts, filesystemBrowse.ts:11-60, searchRanking.ts:22-140.

public struct ProjectFolderBrowseEntry: Sendable, Equatable, Identifiable {
    public var name: String
    public var fullPath: String
    public var id: String { fullPath }

    public init(name: String, fullPath: String) {
        self.name = name
        self.fullPath = fullPath
    }
}

/// RN filesystemEnvironment.browse result: the listed directory and its folders.
public struct ProjectFolderListing: Sendable, Equatable {
    public var parentPath: String
    public var entries: [ProjectFolderBrowseEntry]

    public init(parentPath: String, entries: [ProjectFolderBrowseEntry]) {
        self.parentPath = parentPath
        self.entries = entries
    }
}

/// RN FilesystemBrowseError: the host's failure kind, whether the path is missing, and its sentence.
public struct ProjectFolderBrowseFailure: Error, Sendable, Equatable, LocalizedError {
    public var failure: String
    public var pathMissing: Bool
    public var message: String

    public init(failure: String, pathMissing: Bool, message: String) {
        self.failure = failure
        self.pathMissing = pathMissing
        self.message = message
    }

    public var errorDescription: String? { message }
}

/// A host refusal of create_directory (RN lib/newFolder.ts: \`reason\` plus an optional sentence).
public struct ProjectFolderHostRefusal: Error, Sendable, Equatable {
    public var reason: String
    public var message: String

    public init(reason: String, message: String = "") {
        self.reason = reason
        self.message = message
    }
}

/// The host side of folder browsing; the platform client the trunk keeper wires implements it.
public protocol ProjectFolderBrowsingClient: Sendable {
    /// RN filesystemEnvironment.browse({ partialPath }).
    func browse(environmentID: String, partialPath: String) async throws -> ProjectFolderListing
    /// RN createBrowsedFolderCommand({ parentPath, name }); returns the created folder's name.
    func createFolder(environmentID: String, parentPath: String, name: String) async throws -> String
}

public struct ProjectFolderBrowsePath: Sendable, Equatable {
    public var isBrowsing: Bool
    public var directoryPath: String
    public var filterQuery: String
    public var parentPath: String?
    public var canBrowseUp: Bool
}

// MARK: - Path rules (RN projectPaths.ts:19-209)

private enum FolderPathKind { case unix, windows }

private func folderPathKind(_ value: String) -> FolderPathKind? {
    if isWindowsDrivePath(value) || isUncPath(value) { return .windows }
    if value.hasPrefix("/") { return .unix }
    return nil
}

func folderPreferredSeparator(_ value: String) -> String {
    switch folderPathKind(value) {
    case .windows: return "\\"
    case .unix: return "/"
    case nil: return value.contains("\\") ? "\\" : "/"
    }
}

func folderHasTrailingSeparator(_ value: String) -> Bool {
    if folderPathKind(value) == .unix { return value.hasSuffix("/") }
    return value.hasSuffix("/") || value.hasSuffix("\\")
}

/// Index of the last separator in \`Array(value)\`, or -1.
private func folderLastSeparatorIndex(_ characters: [Character], unix: Bool) -> Int {
    for index in characters.indices.reversed() where characters[index] == "/" || (!unix && characters[index] == "\\") {
        return index
    }
    return -1
}

private func folderLastSeparatorIndex(_ value: String) -> Int {
    folderLastSeparatorIndex(Array(value), unix: folderPathKind(value) == .unix)
}

func folderBrowseLeafSegment(_ currentPath: String) -> String {
    let characters = Array(currentPath)
    return String(characters[(folderLastSeparatorIndex(currentPath) + 1)...])
}

func folderBrowseDirectoryPath(_ currentPath: String) -> String {
    if folderHasTrailingSeparator(currentPath) { return currentPath }
    let index = folderLastSeparatorIndex(currentPath)
    return index < 0 ? currentPath : String(Array(currentPath)[...index])
}

func folderBrowseParentPath(_ currentPath: String) -> String? {
    let trimmed = normalizeProjectPathForDispatch(currentPath)
    if let absolute = splitAbsolutePath(trimmed) {
        if absolute.segments.isEmpty { return nil }
        if absolute.segments.count == 1 { return absolute.root }
        return absolute.root + absolute.segments.dropLast().joined(separator: absolute.separator) + absolute.separator
    }
    let separator = folderPreferredSeparator(currentPath)
    let index = folderLastSeparatorIndex(trimmed)
    if index < 0 { return nil }
    let characters = Array(trimmed)
    if index == 2, trimmed.range(of: "^[a-zA-Z]:", options: .regularExpression) != nil {
        return String(characters[0..<2]) + separator
    }
    return String(characters[...index])
}

func folderCanNavigateUp(_ currentPath: String) -> Bool {
    folderHasTrailingSeparator(currentPath) && folderBrowseParentPath(currentPath) != nil
}

func folderEnsureDirectoryPath(_ currentPath: String) -> String {
    let trimmed = currentPath.trimmingCharacters(in: .whitespacesAndNewlines)
    if trimmed.isEmpty || folderHasTrailingSeparator(trimmed) { return trimmed }
    return trimmed + folderPreferredSeparator(trimmed)
}

private func isFolderBrowseQuery(_ value: String, isWindows: Bool) -> Bool {
    ["./", "../", ".\\", "..\\", "/", "~/"].contains { value.hasPrefix($0) }
        || (isWindows && isWindowsAbsolutePath(value))
}

/// RN getFilesystemBrowsePath (client-runtime state/filesystem.ts:53-70).
public func projectFolderBrowsePath(_ query: String, isWindows: Bool) -> ProjectFolderBrowsePath {
    let isBrowsing = isFolderBrowseQuery(query, isWindows: isWindows)
    // A bare drive has no separator, so it would otherwise filter its own listing by "D:".
    let browseQuery = query.range(of: "^[a-zA-Z]:$", options: .regularExpression) != nil ? query + "\\" : query
    let directoryPath = isBrowsing ? folderBrowseDirectoryPath(browseQuery) : ""
    let filterQuery = isBrowsing && !folderHasTrailingSeparator(browseQuery) ? folderBrowseLeafSegment(browseQuery) : ""
    let parentPath = isBrowsing ? folderBrowseParentPath(directoryPath) : nil
    return ProjectFolderBrowsePath(
        isBrowsing: isBrowsing,
        directoryPath: directoryPath,
        filterQuery: filterQuery,
        parentPath: parentPath,
        canBrowseUp: isBrowsing && folderCanNavigateUp(directoryPath)
    )
}

/// RN appendBrowsePathSegment (projectPaths.ts:162-165).
public func appendFolderBrowsePathSegment(_ currentPath: String, _ segment: String) -> String {
    folderBrowseDirectoryPath(currentPath) + segment + folderPreferredSeparator(currentPath)
}

/// RN getCloneDestinationPath (operations/projects.ts:270-280).
public func projectCloneDestinationPath(_ directoryPath: String, _ directoryName: String?) -> String {
    let name = directoryName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    if name.isEmpty { return directoryPath }
    let base = folderEnsureDirectoryPath(directoryPath)
    return base + (base.hasSuffix("\\") ? name.replacingOccurrences(of: "/", with: "\\") : name)
}

/// RN getCloneDestinationBrowsePath (operations/projects.ts:324-339).
public func projectCloneDestinationBrowsePath(
    browseDirectoryPath: String,
    selectedDirectoryName: String,
    cloneDirectoryName: String,
    caseSensitive: Bool
) -> String {
    let selectedDirectoryPath = appendFolderBrowsePathSegment(browseDirectoryPath, selectedDirectoryName)
    let matches = caseSensitive
        ? selectedDirectoryName == cloneDirectoryName
        : selectedDirectoryName.lowercased() == cloneDirectoryName.lowercased()
    return matches ? selectedDirectoryPath : projectCloneDestinationPath(selectedDirectoryPath, cloneDirectoryName)
}

private func isFolderExplicitRelativePath(_ value: String) -> Bool {
    value == "." || value == ".." || ["./", "../", ".\\", "..\\"].contains { value.hasPrefix($0) }
}

/// RN getAddProjectInitialQuery (operations/projects.ts:216-227).
public func projectAddInitialQuery(_ baseDirectory: String?) -> String {
    let trimmed = baseDirectory?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    if trimmed.isEmpty { return "~/" }
    let anchored = trimmed == "~" || trimmed.hasPrefix("/") || isWindowsAbsolutePath(trimmed)
        || trimmed.hasPrefix("~/") || isFolderExplicitRelativePath(trimmed)
    return folderEnsureDirectoryPath(anchored ? trimmed : "~/" + trimmed)
}

/// RN getCloneDirectoryName (operations/projects.ts:229-249).
public func projectCloneDirectoryName(_ repositoryOrRemoteURL: String?) -> String {
    let trimmed = (repositoryOrRemoteURL ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    let isHostPath = trimmed.hasPrefix("/") || trimmed.hasPrefix("~") || isWindowsAbsolutePath(trimmed)
    let isLocalPath = !trimmed.contains("://") && (isHostPath || isFolderExplicitRelativePath(trimmed))
    let withoutQuery = isLocalPath
        ? trimmed
        : String(trimmed.split(omittingEmptySubsequences: false, whereSeparator: { $0 == "?" || $0 == "#" }).first ?? "")
    let schemeRange = withoutQuery.range(of: "://")
    let hasHost = schemeRange != nil || withoutQuery.range(of: #"^[^/\\:]+@[^/\\:]+:"#, options: .regularExpression) != nil
    let pathPart = schemeRange.map { String(withoutQuery[$0.upperBound...]) } ?? withoutQuery
    let segments = pathPart
        .split(whereSeparator: { $0 == "/" || $0 == "\\" || $0 == ":" })
        .map(String.init)
        .filter { !$0.trimmingCharacters(in: .whitespaces).isEmpty }
    if hasHost && segments.count < 2 { return "" }
    let last = segments.last?.trimmingCharacters(in: .whitespaces) ?? ""
    if hasHost && segments.count == 2 && last.range(of: #"^\d+$"#, options: .regularExpression) != nil { return "" }
    return last.hasSuffix(".git") ? String(last.dropLast(4)) : last
}

// MARK: - Entry filter and ranking (RN filesystemBrowse.ts:11-60, searchRanking.ts:22-140)

private func utf16Index(of needle: [UInt16], in haystack: [UInt16]) -> Int? {
    guard !needle.isEmpty, needle.count <= haystack.count else { return needle.isEmpty ? 0 : nil }
    for start in 0...(haystack.count - needle.count) where Array(haystack[start..<(start + needle.count)]) == needle {
        return start
    }
    return nil
}

private func folderSubsequenceScore(_ value: [UInt16], _ query: [UInt16]) -> Int? {
    if query.isEmpty { return 0 }
    var queryIndex = 0
    var firstMatch = -1
    var previousMatch = -1
    var gapPenalty = 0
    for valueIndex in value.indices where value[valueIndex] == query[queryIndex] {
        if firstMatch == -1 { firstMatch = valueIndex }
        if previousMatch != -1 { gapPenalty += valueIndex - previousMatch - 1 }
        previousMatch = valueIndex
        queryIndex += 1
        if queryIndex == query.count {
            let spanPenalty = valueIndex - firstMatch + 1 - query.count
            let lengthPenalty = min(64, value.count - query.count)
            return firstMatch * 2 + gapPenalty * 3 + spanPenalty + lengthPenalty
        }
    }
    return nil
}

/// RN scoreQueryMatch with the folder browser's ranking (exact 0, prefix 1000, boundary 2000, includes 3000, fuzzy 4000).
private func folderQueryScore(_ valueText: String, _ queryText: String) -> Int? {
    let value = Array(valueText.utf16)
    let query = Array(queryText.utf16)
    if value.isEmpty || query.isEmpty { return nil }
    let penalty = min(64, max(0, value.count - query.count))
    if value == query { return 0 }
    if value.starts(with: query) { return 1000 + penalty }
    var boundary: Int?
    for marker in [" ", "-", "_", "."] {
        if let index = utf16Index(of: Array(marker.utf16) + query, in: value) {
            let matchIndex = index + 1
            if boundary == nil || matchIndex < (boundary ?? Int.max) { boundary = matchIndex }
        }
    }
    if let boundary { return 2000 + boundary * 2 + penalty }
    if let index = utf16Index(of: query, in: value) { return 3000 + index * 2 + penalty }
    if let fuzzy = folderSubsequenceScore(value, query) { return 4000 + fuzzy }
    return nil
}

/// RN filterFilesystemBrowseEntries: hidden folders only when the query starts with ".", best match first.
public func filterProjectFolderEntries(_ entries: [ProjectFolderBrowseEntry], query: String) -> [ProjectFolderBrowseEntry] {
    let normalizedQuery = query.precomposedStringWithCanonicalMapping
    let lowerQuery = query.lowercased()
    let lowerNormalizedQuery = normalizedQuery.lowercased()
    let showHidden = query.hasPrefix(".")
    let candidates = entries.filter { showHidden || !$0.name.hasPrefix(".") }
    if lowerQuery.isEmpty { return candidates }
    let scored: [(entry: ProjectFolderBrowseEntry, score: Int, order: Int)] = candidates.enumerated().compactMap { order, entry in
        let raw = entry.name.lowercased()
        let normalized = entry.name.precomposedStringWithCanonicalMapping.lowercased()
        let rawScore = folderQueryScore(raw, lowerQuery)
        let sameForms = Array(raw.utf16) == Array(normalized.utf16)
            && Array(lowerQuery.utf16) == Array(lowerNormalizedQuery.utf16)
        let normalizedScore = sameForms ? rawScore : folderQueryScore(normalized, lowerNormalizedQuery)
        guard let score = [rawScore, normalizedScore].compactMap({ $0 }).min() else { return nil }
        return (entry, score, order)
    }
    return scored.sorted { $0.score != $1.score ? $0.score < $1.score : $0.order < $1.order }.map(\.entry)
}

// MARK: - Clone parent and New folder rules

/// RN isMissingCloneParentBrowseFailure (AddProjectScreen.logic.ts:12-24).
public func isMissingCloneParentBrowseFailure(cloning: Bool, failure: (any Error)?) -> Bool {
    guard cloning, let browse = failure as? ProjectFolderBrowseFailure else { return false }
    return browse.failure == "read_directory_failed" && browse.pathMissing
}

public enum ProjectFolderCopy {
    // RN: AddProjectScreen.tsx:597-611, NewFolderSheet.tsx:45-102, lib/newFolder.ts:6-42
    public static var browseFolders: String { GoatL10n.sourceText("Browse folders") }
    public static var cannotBrowse: String { GoatL10n.sourceText("This connection cannot browse host folders.") }
    public static var notConnected: String { GoatL10n.sourceText("This environment is not connected.") }
    public static var missingCloneParent: String { GoatL10n.sourceText("This folder does not exist yet. Cloning creates it.") }
    public static var newFolder: String { GoatL10n.sourceText("New folder") }
    public static var folderName: String { GoatL10n.sourceText("Folder name") }
    public static var create: String { GoatL10n.sourceText("Create") }
    public static var invalidName: String { GoatL10n.sourceText("Use a plain folder name: no \u{201C}..\u{201D}, control characters or reserved names.") }
    public static var couldNotCreate: String { GoatL10n.sourceText("The folder could not be created.") }
    public static func newFolderIn(_ location: String) -> String { GoatL10n.sourceText("New folder in \(location)") }
}

/// RN newFolderNameProblem with \`nested: false\` (Add project takes one plain name).
public func projectNewFolderNameProblem(_ name: String) -> String? {
    let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
    if trimmed.isEmpty { return nil }
    if trimmed.contains("/") || trimmed.contains("\\") || trimmed == "." || trimmed == ".." {
        return ProjectFolderCopy.invalidName
    }
    return nil
}

/// RN use-browse-new-folder.tsx:43-48: the typed last segment unless a folder there already has that name.
public func projectNewFolderInitialName(typed: String, existingNames: [String], caseInsensitive: Bool) -> String {
    let trimmed = typed.trimmingCharacters(in: .whitespacesAndNewlines)
    let taken = existingNames.contains { caseInsensitive ? $0.lowercased() == trimmed.lowercased() : $0 == trimmed }
    return !trimmed.isEmpty && !taken ? trimmed : ""
}

/// RN newFolderErrorMessage (lib/newFolder.ts:6-42).
public func projectNewFolderErrorMessage(_ error: any Error) -> String {
    guard let refusal = error as? ProjectFolderHostRefusal else { return ProjectFolderCopy.couldNotCreate }
    switch refusal.reason {
    case "already_exists": return GoatL10n.sourceText("A file or folder with this name already exists.")
    case "invalid_name": return ProjectFolderCopy.invalidName
    case "workspace_path_outside_root", "resolved_path_outside_root": return GoatL10n.sourceText("The folder has to stay inside this workspace.")
    case "permission_denied": return GoatL10n.sourceText("Permission denied creating the folder.")
    case "parent_missing": return GoatL10n.sourceText("The parent folder no longer exists.")
    case "protected_location": return GoatL10n.sourceText("Folders cannot be created in this location.")
    case "not_connected": return GoatL10n.sourceText("The environment is not connected.")
    case "unsupported", "bad_frame", "unknown_frame", "not_authorized": return GoatL10n.sourceText("This connection cannot make folders.")
    case "create_directory_failed": return ProjectFolderCopy.couldNotCreate
    default:
        let message = refusal.message.trimmingCharacters(in: .whitespacesAndNewlines)
        return message.isEmpty ? ProjectFolderCopy.couldNotCreate : message
    }
}

