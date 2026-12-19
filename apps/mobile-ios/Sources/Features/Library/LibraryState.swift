import Foundation

public enum LibrarySettingsLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(LibrarySettingsSnapshot)
    case failed(String)
}

public enum VolatileCacheClearState: Sendable, Equatable {
    case idle
    case clearing
    case cleared(preservedDurableCount: Int)
    case failed(String)
}

/// Supported built-in destinations for Library workspace section rows (`P0-7`).
/// Sections without a wired destination omit interactive disclosure chevrons unless an external handler is attached.
public enum LibrarySectionDestination: Sendable, Equatable {
    case pullRequests
    case archivedThreads
    case files
    case diff
    case terminal

    public static func resolve(sectionID: String) -> LibrarySectionDestination? {
        switch sectionID {
        case "pull-requests":
            return .pullRequests
        case "archive":
            return .archivedThreads
        case "files":
            return .files
        case "diff":
            return .diff
        case "terminal":
            return .terminal
        default:
            return nil
        }
    }
}

/// Resolution outcome when jumping from a Pull Request detail sheet to its diff in Library.
public enum LibraryPullRequestDiffResolution: Sendable, Equatable {
    case linkedThread(threadID: String, initialFilePath: String?)
    case unavailable(message: String, externalURL: URL?)
}

/// Exact RN `LibraryTabScreen` 3-way segmented control (`Files | Memory | Artifacts`).
public enum LibrarySegment: String, CaseIterable, Identifiable, Sendable {
    case files = "Files"
    case memory = "Memory"
    case artifacts = "Artifacts"

    public var id: String { rawValue }
}

/// Load state of the workspace root listed by the Library Files segment.
public enum LibraryFilesRootState: Sendable, Equatable {
    case idle
    case loading
    case loaded([FileTreeEntryItem])
    case failed(String)
}
