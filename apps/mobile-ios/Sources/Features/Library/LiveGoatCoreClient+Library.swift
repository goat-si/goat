import Foundation

extension LiveGoatCoreClient: GoatLibraryClientProtocol {
    public func loadLibraryProjects(machineID: String) async -> [LibraryProject] {
        guard memoryAttachment(machineID)?.scopes.contains("orchestration:read") == true else { return [] }
        let threads = frames.liveThreads(environmentID: machineID).filter { !$0.isArchived && $0.machineID == machineID }
        let counts = Dictionary(grouping: threads, by: \.projectID).mapValues(\.count)
        return frames.catalog.liveProjects(environmentID: machineID).filter { !$0.isArchived && !$0.isScratch }.map {
            LibraryProject(id: $0.id, machineID: machineID, title: $0.title, workspaceRoot: $0.workspaceRoot,
                           activeThreadCount: counts[$0.id, default: 0])
        }
    }

    public func loadPhoneCapabilities(machineID: String) async throws -> [String]? {
        guard let session = memoryAttachment(machineID) else { return nil }
        return session.capabilities.filter { $0 != goat2PhoneCapabilityHostMemory || session.readable }
    }

    public func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot {
        let snapshot = try await loadHostMemorySnapshot(environmentID: machineID)
        let status = snapshot.status.map {
            HostMemoryStatusSnapshot(syncEnabled: $0.syncEnabled, fileCount: $0.fileCount, conflictCount: $0.conflictCount)
        }
        let files = snapshot.files.map {
            HostMemoryFileEntry(path: $0.path, bytes: $0.bytes, hasConflict: $0.hasConflict, provenance: $0.provenance,
                                title: $0.title, subtitle: $0.subtitle, summary: $0.summary)
        }
        return .init(status: status, files: files, available: snapshot.available)
    }

    public func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        let doc = try await readHostMemoryFile(environmentID: machineID, path: path)
        return .init(path: doc.path, content: doc.content, bytes: doc.bytes)
    }
}

extension DeferredLiveGoatCoreClient: GoatLibraryClientProtocol {
    func loadLibraryProjects(machineID: String) async -> [LibraryProject] {
        await GoatLibraryClientResolver.resolve(resolveForPenPairing()).loadLibraryProjects(machineID: machineID)
    }

    func loadPhoneCapabilities(machineID: String) async throws -> [String]? {
        try await GoatLibraryClientResolver.resolve(resolveForPenPairing()).loadPhoneCapabilities(machineID: machineID)
    }

    func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot {
        try await GoatLibraryClientResolver.resolve(resolveForPenPairing()).loadHostMemorySnapshot(machineID: machineID)
    }

    func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        try await GoatLibraryClientResolver.resolve(resolveForPenPairing()).readHostMemoryFile(machineID: machineID, path: path)
    }
}

extension CutoverGatedGoatCoreClient: GoatLibraryClientProtocol {
    public func loadLibraryProjects(machineID: String) async -> [LibraryProject] {
        guard (try? await ensureCutoverAllowed(operation: "loading library projects")) != nil else { return [] }
        return await GoatLibraryClientResolver.resolve(underlying).loadLibraryProjects(machineID: machineID)
    }

    public func loadPhoneCapabilities(machineID: String) async throws -> [String]? {
        try await ensureCutoverAllowed(operation: "loading phone capabilities")
        return try await GoatLibraryClientResolver.resolve(underlying).loadPhoneCapabilities(machineID: machineID)
    }

    public func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot {
        try await ensureCutoverAllowed(operation: "loading host memory")
        return try await GoatLibraryClientResolver.resolve(underlying).loadHostMemorySnapshot(machineID: machineID)
    }

    public func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        try await ensureCutoverAllowed(operation: "reading host memory")
        return try await GoatLibraryClientResolver.resolve(underlying).readHostMemoryFile(machineID: machineID, path: path)
    }
}
