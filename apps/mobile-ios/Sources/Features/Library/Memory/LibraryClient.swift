import Foundation

/// A project on a machine, as the Library Files segment lists it (RN `state/projects` project rows:
/// `title`, `workspaceRoot`, used at `LibraryTabScreen.tsx:219-230,547-591`).
public struct LibraryProject: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let machineID: String
    public let title: String
    public let workspaceRoot: String
    /// Threads in this project that are neither archived nor deleted (RN `libraryThreadTallies.ts`).
    public let activeThreadCount: Int

    public init(id: String, machineID: String, title: String, workspaceRoot: String, activeThreadCount: Int) {
        self.id = id
        self.machineID = machineID
        self.title = title
        self.workspaceRoot = workspaceRoot
        self.activeThreadCount = activeThreadCount
    }
}

/// A file saved by GOAT Bot workers on a machine (RN `MobileBotLibrary.tsx`).
public struct LibraryBotFileEntry: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { artifactID ?? relativePath }
    public let relativePath: String
    public let sizeBytes: Int64
    public let updatedAt: Date?
    public let artifactID: String?

    public init(
        relativePath: String,
        sizeBytes: Int64 = 0,
        updatedAt: Date? = nil,
        artifactID: String? = nil
    ) {
        self.relativePath = relativePath
        self.sizeBytes = max(0, sizeBytes)
        self.updatedAt = updatedAt
        self.artifactID = artifactID
    }

    public var name: String {
        let trimmed = relativePath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        return trimmed.split(separator: "/").last.map(String.init) ?? trimmed
    }

    public var folder: String {
        let trimmed = relativePath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let parts = trimmed.split(separator: "/")
        guard parts.count > 1 else { return "" }
        return parts.dropLast().joined(separator: "/")
    }

    public var isMedia: Bool {
        let ext = (name as NSString).pathExtension.lowercased()
        return Self.mediaExtensions.contains(ext)
    }

    private static let mediaExtensions: Set<String> = [
        "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "svg", "bmp", "tiff",
        "mp4", "mov", "m4v", "webm", "mp3", "m4a", "wav", "aac", "ogg", "flac",
    ]
}

/// The host phone capability that turns on host memory browsing (RN `goat2PhoneCapabilities.ts:17`).
public let goat2PhoneCapabilityHostMemory = "host_memory"

/// What the Library tab reads from a paired machine. A core client opts in by conforming.
public protocol GoatLibraryClientProtocol: Sendable {
    /// Projects of one machine. RN reads them from the synced project shell (an atom with no error
    /// path), so this is the synced list: empty until the machine has synced any.
    func loadLibraryProjects(machineID: String) async -> [LibraryProject]
    /// The host's phone capabilities. nil means the machine has no session yet (not loaded), which is
    /// a different answer from a host that advertises nothing.
    func loadPhoneCapabilities(machineID: String) async throws -> [String]?
    /// Host memory listing. A host without memory browsing answers `HostMemorySnapshot.unavailable`.
    func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot
    func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument
    /// Real GOAT Bot standing notes for the Library > Memory footer (`list_bot_notes`).
    func loadBotNotes(machineID: String, botID: String) async throws -> BotNotesSnapshot
    /// Files saved by GOAT Bot workers on the machine (`MobileBotLibrary`).
    func loadBotFiles(machineID: String) async throws -> [LibraryBotFileEntry]
    /// Archived threads for one machine shown in Library.
    func loadArchivedThreads(machineID: String) async -> [ThreadSummary]
    /// Permanently deletes an archived thread on the machine (`delete_thread`).
    func deleteArchivedThread(machineID: String, threadID: String) async throws
}

public extension GoatLibraryClientProtocol {
    func loadBotNotes(machineID: String, botID: String) async throws -> BotNotesSnapshot {
        _ = (machineID, botID)
        return BotNotesSnapshot(revision: nil, notes: [], truncated: false)
    }

    func loadBotFiles(machineID: String) async throws -> [LibraryBotFileEntry] {
        _ = machineID
        return []
    }

    func loadArchivedThreads(machineID: String) async -> [ThreadSummary] {
        _ = machineID
        return []
    }

    func deleteArchivedThread(machineID: String, threadID: String) async throws {
        _ = (machineID, threadID)
        throw GoatCoreError.coreBindingNotAttached(operation: "deleteArchivedThread")
    }
}

/// The Library client for a core client that has no Library calls. It gives RN's own answers for a
/// session whose client lacks the methods: no capabilities (`goat2PhoneCapabilities.ts:62-64`) and memory
/// unavailable (`hostMemoryClient.ts:159-163`). It has no synced projects, and memory reads fail.
public struct UnattachedLibraryClient: GoatLibraryClientProtocol {
    public init() {}

    public func loadLibraryProjects(machineID: String) async -> [LibraryProject] {
        []
    }

    public func loadPhoneCapabilities(machineID: String) async throws -> [String]? {
        []
    }

    public func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot {
        .unavailable
    }

    public func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        throw HostMemoryLocalError.readUnavailable
    }
}

public enum GoatLibraryClientResolver {
    /// The Library calls of a core client when it offers them, else the unattached client.
    public static func resolve(_ client: any GoatCoreClientProtocol) -> any GoatLibraryClientProtocol {
        (client as? any GoatLibraryClientProtocol) ?? UnattachedLibraryClient()
    }

    /// The artifact calls of a core client when it offers them, else the unattached client.
    public static func resolveArtifacts(_ client: any GoatCoreClientProtocol) -> any GoatArtifactsClientProtocol {
        (client as? any GoatArtifactsClientProtocol) ?? UnattachedArtifactsClient()
    }
}
