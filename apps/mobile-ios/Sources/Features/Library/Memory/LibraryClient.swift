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

/// The host phone capability that turns on host memory browsing (RN `goat2PhoneCapabilities.ts:17`).
public let goat2PhoneCapabilityHostMemory = "host_memory"

/// What the Library tab reads from a paired machine. The native core has no such calls yet: the RN call
/// sites are `state/projects` (projects), `goat2.phoneCapabilities` (`goat2PhoneCapabilities.ts:50-72`),
/// `goat2.memoryStatus` + `goat2.memoryListFiles` (`hostMemoryClient.ts:136-199`) and
/// `goat2.memoryReadFile` (`hostMemoryClient.ts:201-230`). A core client opts in by conforming.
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
