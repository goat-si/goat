import Foundation

// MARK: - Diff Viewer Models (aligned 1:1 with M1-H1 `domains_mvp_ffi::diff_read`)

public enum DiffScope: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case workingTree = "Working Tree"
    case staged = "Staged"
    case branchBase = "Branch Base"

    public var id: String { rawValue }
}

public enum DiffFileStatus: String, Sendable, Equatable, Codable {
    case added
    case modified
    case deleted
    case renamed
    case binary

    public var shortCode: String {
        switch self {
        case .added: return "A"
        case .modified: return "M"
        case .deleted: return "D"
        case .renamed: return "R"
        case .binary: return "B"
        }
    }
}

public enum DiffLineKind: String, Sendable, Equatable, Codable {
    case context
    case addition
    case deletion
    case noNewline
}

public struct DiffLineItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let kind: DiffLineKind
    public let oldLine: Int?
    public let newLine: Int?
    public let content: String

    public init(
        id: String? = nil,
        kind: DiffLineKind,
        oldLine: Int?,
        newLine: Int?,
        content: String
    ) {
        self.id = id ?? "\(kind.rawValue)-\(oldLine ?? -1)-\(newLine ?? -1)-\(content)"
        self.kind = kind
        self.oldLine = oldLine
        self.newLine = newLine
        self.content = content
    }
}

public struct DiffHunkItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let header: String
    public let heading: String?
    public let oldStart: Int
    public let oldCount: Int
    public let newStart: Int
    public let newCount: Int
    public let lines: [DiffLineItem]

    public init(
        id: String? = nil,
        header: String,
        heading: String? = nil,
        oldStart: Int,
        oldCount: Int,
        newStart: Int,
        newCount: Int,
        lines: [DiffLineItem]
    ) {
        self.id = id ?? "\(oldStart):\(oldCount)->\(newStart):\(newCount)"
        self.header = header
        self.heading = heading
        self.oldStart = oldStart
        self.oldCount = oldCount
        self.newStart = newStart
        self.newCount = newCount
        self.lines = lines
    }
}

public struct DiffFileSummaryItem: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { path }
    public let path: String
    public let oldPath: String?
    public let status: DiffFileStatus
    public let additions: Int
    public let deletions: Int
    public let isBinary: Bool
    public let isTruncated: Bool
    public let reviewed: Bool
    public let syntaxHint: String

    public init(
        path: String,
        oldPath: String? = nil,
        status: DiffFileStatus,
        additions: Int,
        deletions: Int,
        isBinary: Bool = false,
        isTruncated: Bool = false,
        reviewed: Bool = false,
        syntaxHint: String = "text"
    ) {
        self.path = path
        self.oldPath = oldPath
        self.status = status
        self.additions = additions
        self.deletions = deletions
        self.isBinary = isBinary
        self.isTruncated = isTruncated
        self.reviewed = reviewed
        self.syntaxHint = syntaxHint
    }
}

public struct DiffFileDetail: Sendable, Equatable, Hashable {
    public let summary: DiffFileSummaryItem
    public let truncationReason: String?
    public let hunks: [DiffHunkItem]

    public init(
        summary: DiffFileSummaryItem,
        truncationReason: String? = nil,
        hunks: [DiffHunkItem]
    ) {
        self.summary = summary
        self.truncationReason = truncationReason
        self.hunks = hunks
    }
}

public struct DiffSnapshot: Sendable, Equatable {
    public let scope: DiffScope
    public let revision: UInt64
    public let totalFiles: Int
    public let reviewedFiles: Int
    public let totalAdditions: Int
    public let totalDeletions: Int
    public let files: [DiffFileSummaryItem]

    public init(
        scope: DiffScope,
        revision: UInt64,
        totalFiles: Int,
        reviewedFiles: Int,
        totalAdditions: Int,
        totalDeletions: Int,
        files: [DiffFileSummaryItem]
    ) {
        self.scope = scope
        self.revision = revision
        self.totalFiles = totalFiles
        self.reviewedFiles = reviewedFiles
        self.totalAdditions = totalAdditions
        self.totalDeletions = totalDeletions
        self.files = files
    }
}

// MARK: - Files Browser Models (aligned 1:1 with M1-H1 `domains_mvp_ffi::files`)

public enum FileEntryKind: String, Sendable, Equatable, Codable {
    case file
    case directory
    case symlink
}

public struct FileTreeEntryItem: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { path }
    public let path: String
    public let name: String
    public let kind: FileEntryKind
    public let depth: Int
    public let sizeBytes: UInt64?
    public let ignored: Bool
    public let expanded: Bool
    public let loaded: Bool

    public init(
        path: String,
        name: String,
        kind: FileEntryKind,
        depth: Int,
        sizeBytes: UInt64? = nil,
        ignored: Bool = false,
        expanded: Bool = false,
        loaded: Bool = true
    ) {
        self.path = path
        self.name = name
        self.kind = kind
        self.depth = depth
        self.sizeBytes = sizeBytes
        self.ignored = ignored
        self.expanded = expanded
        self.loaded = loaded
    }
}

public struct FilePreviewMetaItem: Sendable, Equatable, Hashable {
    public let path: String
    public let totalBytes: UInt64
    public let totalLines: Int
    public let isBinary: Bool
    public let truncated: Bool
    public let maxPreviewBytes: UInt64
    public let exceedsSizeLimit: Bool

    public init(
        path: String,
        totalBytes: UInt64,
        totalLines: Int,
        isBinary: Bool,
        truncated: Bool,
        maxPreviewBytes: UInt64 = 262_144,
        exceedsSizeLimit: Bool = false
    ) {
        self.path = path
        self.totalBytes = totalBytes
        self.totalLines = totalLines
        self.isBinary = isBinary
        self.truncated = truncated
        self.maxPreviewBytes = maxPreviewBytes
        self.exceedsSizeLimit = exceedsSizeLimit
    }
}

public struct FileLineItem: Identifiable, Sendable, Equatable, Hashable {
    public var id: Int { lineNumber }
    public let lineNumber: Int
    public let text: String

    public init(lineNumber: Int, text: String) {
        self.lineNumber = lineNumber
        self.text = text
    }
}

public struct FileLineSliceItem: Sendable, Equatable, Hashable {
    public let path: String
    public let startLine: Int
    public let endLine: Int
    public let totalLines: Int
    public let isBinary: Bool
    public let hasMore: Bool
    public let lines: [FileLineItem]

    public init(
        path: String,
        startLine: Int,
        endLine: Int,
        totalLines: Int,
        isBinary: Bool,
        hasMore: Bool,
        lines: [FileLineItem]
    ) {
        self.path = path
        self.startLine = startLine
        self.endLine = endLine
        self.totalLines = totalLines
        self.isBinary = isBinary
        self.hasMore = hasMore
        self.lines = lines
    }
}

public struct FilePreviewResult: Sendable, Equatable, Hashable {
    public let meta: FilePreviewMetaItem
    public let slice: FileLineSliceItem?
    public let syntaxHint: String

    /// Defense-in-depth fail-closed binary check (honors either meta or slice flag).
    public var isBinaryBlocked: Bool {
        meta.isBinary || (slice?.isBinary == true)
    }

    /// Defense-in-depth fail-closed size check (honors either explicit flag or byte ceiling).
    public var isOversizedBlocked: Bool {
        meta.exceedsSizeLimit || meta.totalBytes > meta.maxPreviewBytes
    }

    public init(meta: FilePreviewMetaItem, slice: FileLineSliceItem?, syntaxHint: String = "text") {
        self.meta = meta
        self.slice = slice
        self.syntaxHint = syntaxHint
    }
}

public struct FileSearchMatchItem: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { path }
    public let path: String
    public let name: String
    public let kind: FileEntryKind
    public let score: Int

    public init(path: String, name: String, kind: FileEntryKind, score: Int) {
        self.path = path
        self.name = name
        self.kind = kind
        self.score = score
    }
}

public struct FilesSnapshot: Sendable, Equatable {
    public let revision: UInt64
    public let cachedDirectoryCount: Int
    public let cachedPreviewCount: Int
    public let visibleEntries: [FileTreeEntryItem]

    public init(
        revision: UInt64,
        cachedDirectoryCount: Int,
        cachedPreviewCount: Int,
        visibleEntries: [FileTreeEntryItem]
    ) {
        self.revision = revision
        self.cachedDirectoryCount = cachedDirectoryCount
        self.cachedPreviewCount = cachedPreviewCount
        self.visibleEntries = visibleEntries
    }
}

/// Text returned by the workspace file reader, including whether the host truncated it.
/// The workspace a Files screen shows: the machine and, optionally, the thread, project and folder (RN ThreadFiles /
/// ProjectFiles params, `ThreadFilesRouteScreen.tsx:248-266`, pushed by `LibraryTabScreen.tsx:560-565`).
public struct FilesScope: Sendable, Hashable {
    public let environmentId: String
    public let threadId: String?
    public let projectId: String?
    public let cwd: String?

    public init(environmentId: String, threadId: String? = nil, projectId: String? = nil, cwd: String? = nil) {
        self.environmentId = environmentId
        self.threadId = threadId
        self.projectId = projectId
        self.cwd = cwd
    }

    /// A thread's own workspace, the scope the thread-keyed file calls already serve.
    public static func thread(_ threadID: String?, environmentId: String = "") -> FilesScope {
        FilesScope(environmentId: environmentId, threadId: threadID)
    }

    /// True when the scope is exactly one thread's workspace (a thread, and no project or folder).
    public var isThreadOnly: Bool { threadId != nil && projectId == nil && cwd == nil }
}

public struct GoatFileContent: Sendable, Equatable {
    public let contents: String
    public let truncated: Bool

    public init(contents: String, truncated: Bool) {
        self.contents = contents
        self.truncated = truncated
    }
}

/// A host's refusal to create a folder, with RN's reason codes (`apps/mobile/src/lib/newFolder.ts:10-33`).
public struct GoatFolderRefusal: Error, Sendable, Equatable {
    public let reason: String
    public let message: String?

    public init(reason: String, message: String? = nil) {
        self.reason = reason
        self.message = message
    }
}
