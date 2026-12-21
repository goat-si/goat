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

    public func loadBotNotes(machineID: String, botID: String) async throws -> BotNotesSnapshot {
        let explicit = botID.trimmingCharacters(in: .whitespacesAndNewlines)
        let primaryID = explicit.isEmpty ? resolveMainBotID(for: machineID) : explicit
        do {
            return try await listBotNotes(environmentID: machineID, botID: primaryID)
        } catch {
            // If no explicit bot ID was supplied and the fallback main ID ("goat") returned not-found
            // on a legacy host whose main bot is named "main", retry once with "main".
            let lower = error.localizedDescription.lowercased()
            if explicit.isEmpty, primaryID == "goat",
               lower.contains("not found") || lower.contains("botnotfound") || lower.contains("unknown bot") {
                return try await listBotNotes(environmentID: machineID, botID: "main")
            }
            throw error
        }
    }

    /// Resolves the host's actual main bot ID (`isMain` profile -> `poolOwner.mainBotID` -> first
    /// profile -> GOAT 2 default `"goat"`), never blindly sending `"main"` to a GOAT 2 host.
    internal func resolveMainBotID(for machineID: String) -> String {
        let botSnap = frames.botSettings.snapshot(for: machineID)
        if !botSnap.botsByID.isEmpty {
            let parsed = frames.parsedBotProfiles(environmentID: machineID, botsByID: botSnap.botsByID)
            if let main = parsed.first(where: \.isMain), !main.id.isEmpty {
                return main.id
            }
            if let first = parsed.first, !first.id.isEmpty {
                return first.id
            }
        }
        if let poolMain = frames.catalog.poolOwner(for: machineID)?.mainBotID, !poolMain.isEmpty {
            return poolMain
        }
        return "goat"
    }

    public func loadBotFiles(machineID: String) async throws -> [LibraryBotFileEntry] {
        let artifacts = try await listArtifacts(machineID: machineID)
        return artifacts
            .sorted { $0.updatedAt > $1.updatedAt }
            .map { record in
                let ext = Self.defaultExtension(forArtifactKind: record.kind)
                let cleanTitle = record.title.trimmingCharacters(in: .whitespacesAndNewlines)
                let baseName = cleanTitle.isEmpty ? record.artifactId : cleanTitle
                let hasExt = (baseName as NSString).pathExtension.isEmpty == false
                let fileName = (hasExt || ext.isEmpty) ? baseName : "\(baseName).\(ext)"
                return LibraryBotFileEntry(
                    relativePath: "\(record.kind)/\(fileName)",
                    sizeBytes: 0,
                    updatedAt: record.updatedAt,
                    artifactID: record.artifactId
                )
            }
    }

    public func loadArchivedThreads(machineID: String) async -> [ThreadSummary] {
        guard memoryAttachment(machineID)?.scopes.contains("orchestration:read") == true else { return [] }
        return frames.liveThreads(environmentID: machineID)
            .filter { $0.isArchived && $0.machineID == machineID }
            .sorted { ($0.updatedAt ?? .distantPast) > ($1.updatedAt ?? .distantPast) }
    }

    public func deleteArchivedThread(machineID: String, threadID: String) async throws {
        let scoped = HostScopedThreadID.environmentID(from: threadID) != nil
            ? threadID
            : HostScopedThreadID.format(environmentID: machineID, threadID: threadID)
        try await deleteThread(threadID: scoped)
    }

    private static func defaultExtension(forArtifactKind kind: String) -> String {
        switch kind.lowercased() {
        case "markdown": return "md"
        case "html": return "html"
        case "svg": return "svg"
        case "mermaid": return "mmd"
        case "chart_json": return "json"
        default: return ""
        }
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

    func loadBotNotes(machineID: String, botID: String) async throws -> BotNotesSnapshot {
        try await GoatLibraryClientResolver.resolve(resolveForPenPairing()).loadBotNotes(machineID: machineID, botID: botID)
    }

    func loadBotFiles(machineID: String) async throws -> [LibraryBotFileEntry] {
        try await GoatLibraryClientResolver.resolve(resolveForPenPairing()).loadBotFiles(machineID: machineID)
    }

    func loadArchivedThreads(machineID: String) async -> [ThreadSummary] {
        await GoatLibraryClientResolver.resolve(resolveForPenPairing()).loadArchivedThreads(machineID: machineID)
    }

    func deleteArchivedThread(machineID: String, threadID: String) async throws {
        try await GoatLibraryClientResolver.resolve(resolveForPenPairing()).deleteArchivedThread(machineID: machineID, threadID: threadID)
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

    public func loadBotNotes(machineID: String, botID: String) async throws -> BotNotesSnapshot {
        try await ensureCutoverAllowed(operation: "loading bot notes")
        return try await GoatLibraryClientResolver.resolve(underlying).loadBotNotes(machineID: machineID, botID: botID)
    }

    public func loadBotFiles(machineID: String) async throws -> [LibraryBotFileEntry] {
        try await ensureCutoverAllowed(operation: "loading bot files")
        return try await GoatLibraryClientResolver.resolve(underlying).loadBotFiles(machineID: machineID)
    }

    public func loadArchivedThreads(machineID: String) async -> [ThreadSummary] {
        guard (try? await ensureCutoverAllowed(operation: "loading archived threads")) != nil else { return [] }
        return await GoatLibraryClientResolver.resolve(underlying).loadArchivedThreads(machineID: machineID)
    }

    public func deleteArchivedThread(machineID: String, threadID: String) async throws {
        try await ensureCutoverAllowed(operation: "deleting archived thread")
        try await GoatLibraryClientResolver.resolve(underlying).deleteArchivedThread(machineID: machineID, threadID: threadID)
    }
}
