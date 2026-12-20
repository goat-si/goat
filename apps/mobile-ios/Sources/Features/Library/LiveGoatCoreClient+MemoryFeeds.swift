import Foundation

extension LiveGoatCoreClient {
    public func subscribeMemoryStatus(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error> {
        try memoryStatusFeed(memorySession(environmentID), timeout: .seconds(10))
    }

    private func memoryStatusFeed<Status: Decodable & Sendable>(
        _ session: LiveMemorySession, timeout: Duration
    ) throws -> AsyncThrowingStream<Status, any Error> {
        try frames.memory.subscribe(session, bridge: bridge, topic: "subscribe_memory", response: "memory_status", timeout: timeout) { frame in
            guard let status = frame["status"] else { throw HostMemoryLocalError.loadFailed }
            return try Self.decodeMemory(status)
        }
    }

    public func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot {
        guard let session = memoryAttachment(environmentID) else { throw HostMemoryLocalError.notConnected }
        guard session.readable else { return .init(status: nil, files: [], available: false) }
        // RN hostMemoryClient.ts:165-197: status is optional, while a list failure is not an empty library.
        // Run `subscribe_memory` and `memory_list_files` concurrently so a slow/stalled status stream
        // never blocks listing files for 3s; once files arrive, allow a brief grace window for status
        // before cancelling the status subscription cleanly.
        let statusTask = Task<GoatCoreMemoryStatus?, Never> { [weak self] in
            guard let self else { return nil }
            return try? await self.firstMemoryStatus(session)
        }
        defer { statusTask.cancel() }
        let files = try await listMemoryFiles(environmentID: environmentID, includeConflicts: true)
        try checkMemorySession(session)
        let graceNs = lock.withLock { memoryStatusGraceAfterFilesNanoseconds }
        let status: GoatCoreMemoryStatus? = await withTaskGroup(of: GoatCoreMemoryStatus?.self) { group in
            group.addTask {
                await withTaskCancellationHandler {
                    await statusTask.value
                } onCancel: {
                    statusTask.cancel()
                }
            }
            group.addTask {
                if graceNs > 0 { try? await Task.sleep(nanoseconds: graceNs) }
                return nil
            }
            let first = await group.next() ?? nil
            statusTask.cancel()
            group.cancelAll()
            return first
        }
        statusTask.cancel()
        try checkMemorySession(session)
        return .init(status: status, files: files, available: true)
    }

    private func firstMemoryStatus(_ session: LiveMemorySession) async throws -> GoatCoreMemoryStatus? {
        let feed: AsyncThrowingStream<GoatCoreMemoryStatus, any Error> = try memoryStatusFeed(session, timeout: .seconds(3))
        for try await value in feed { return value }
        return nil
    }

    public func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> {
        let session = try memorySession(environmentID, requiring: "orchestration:read")
        return try frames.memory.subscribe(session, bridge: bridge, topic: "subscribe_settings", response: "settings") { frame in
            guard let settings = frame["settings"], frame["settingsReadIssue"] == nil else {
                throw GoatCoreError.rpcFailure(message: "The host could not read its memory settings.")
            }
            let values: GoatCoreMemorySettingsPatch = try Self.decodeMemory(settings)
            // HostSettings omits default fields. Match goat2MemorySettingsFrom in memoryMethods.ts.
            return .init(state: session.settingsAccess, settings: .init(
                memoryEnabled: values.memoryEnabled ?? true, episodicRetention: values.memoryEpisodicRetention ?? "90d",
                dreamEnabled: values.memoryDreamEnabled ?? true, dreamRequireL1Approval: values.memoryDreamRequireL1Approval ?? true,
                dreamAuthorizedProviders: values.memoryDreamAuthorizedProviders ?? []
            ))
        }
    }

    public func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws {
        let session = try memorySession(environmentID, requiring: "settings:write")
        guard session.settingsAccess == "writable", !frames.botSettings.snapshot(for: environmentID).settingsReadIssuePresent else {
            throw GoatCoreError.rpcFailure(message: "Memory settings cannot be changed on this host.")
        }
        guard patch != GoatCoreMemorySettingsPatch() else {
            throw GoatCoreError.rpcFailure(message: "No memory settings were provided.")
        }
        let params = String(decoding: try JSONEncoder().encode(patch), as: UTF8.self)
        _ = try await performCanonicalRPC(environmentID: environmentID, method: "update_settings", paramsJSON: params,
                                          clientRequestID: UUID().uuidString, expectedSocketID: session.socketID)
        try checkMemorySession(session)
    }

    public func loadMemoryDreamProviders(environmentID: String) async throws -> [GoatCoreMemoryDreamProvider] {
        let session = try memorySession(environmentID, requiring: "orchestration:read")
        let feed = try frames.memory.subscribe(session, bridge: bridge, topic: "subscribe_providers", response: "providers") { frame in
            guard let rows = frame["providers"] as? [[String: Any]] else {
                throw GoatCoreError.rpcFailure(message: "The host did not return providers.")
            }
            return try rows.map(Self.memoryProvider)
        }
        for try await providers in feed {
            try checkMemorySession(session)
            return providers
        }
        throw CancellationError()
    }

    private static func memoryProvider(_ row: [String: Any]) throws -> GoatCoreMemoryDreamProvider {
        guard let id = row["instanceId"] as? String, !id.isEmpty,
              let driver = row["driver"] as? String, let probe = row["probe"] as? [String: Any],
              let auth = probe["auth"] as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: "Invalid provider from host.")
        }
        let status = auth["status"] as? String
        let routed = status == "unknown" && !(auth["endpoint"] as? String ?? "").isEmpty
        let ready = row["enabled"] as? Bool == true && probe["installed"] as? Bool == true
            && probe["cli"] as? String != "missing" && probe["status"] as? String == "ready"
            && (status == "authenticated" || routed) && auth["expired"] as? Bool != true
            && auth["planRequired"] as? Bool != true && auth["action"] == nil
        let display = row["displayName"] as? String
        let label = SettingsProviderAccountsSelection.label(driver: driver, instanceID: id) ?? driver
        let name = driver == "acpRegistry" ? (display ?? row["acpAgentId"] as? String ?? id)
            : (display.map { "\(label) · \($0)" } ?? label)
        return .init(instanceId: id, name: name, canAuthorize: ready)
    }
}
