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

/// Resolution outcome when jumping from a Pull Request detail sheet to its diff in Library.
public enum LibraryPullRequestDiffResolution: Sendable, Equatable {
    case linkedThread(threadID: String, initialFilePath: String?)
    case unavailable(message: String, externalURL: URL?)
}

/// RN `LibraryTabScreen` segments in order (`LibraryTabScreen.tsx:381-386`). The tab opens on Memory (`:132`).
public enum LibrarySegment: String, CaseIterable, Identifiable, Sendable {
    case files = "Files"
    case memory = "Memory"
    case artifacts = "Artifacts"

    public var id: String { rawValue }
}

