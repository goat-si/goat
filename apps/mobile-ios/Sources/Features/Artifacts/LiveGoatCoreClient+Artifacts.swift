import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

private struct WireArtifactRecord: Decodable {
    let artifactId: String
    let title: String
    let kind: String
    let latestVersion: Int
    let latestVersionId: String
    let createdAtMs: Double
    let updatedAtMs: Double
    let starred: Bool?
    let versionCount: Int?
    let pinnedCount: Int?

    func toModel() -> ArtifactRecord? {
        let id = artifactId.trimmingCharacters(in: .whitespacesAndNewlines)
        let k = kind.trimmingCharacters(in: .whitespacesAndNewlines)
        let vid = latestVersionId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !id.isEmpty, !k.isEmpty, !vid.isEmpty else { return nil }
        return ArtifactRecord(
            artifactId: id, title: title, kind: k, latestVersion: latestVersion, latestVersionId: vid,
            updatedAt: Date(timeIntervalSince1970: updatedAtMs / 1000.0),
            createdAt: Date(timeIntervalSince1970: createdAtMs / 1000.0),
            starred: starred ?? false, versionCount: versionCount, pinnedCount: pinnedCount
        )
    }
}

private struct WireArtifactVersionRecord: Decodable {
    let artifactId: String
    let version: Int
    let versionId: String
    let contentSha256: String
    let rawBytes: Int
    let pinned: Bool
    let change: String
    let createdAtMs: Double

    func toModel() -> ArtifactVersionRecord? {
        let id = artifactId.trimmingCharacters(in: .whitespacesAndNewlines)
        let vid = versionId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !id.isEmpty, !vid.isEmpty else { return nil }
        return ArtifactVersionRecord(
            artifactId: id, version: version, versionId: vid, contentSha256: contentSha256,
            rawBytes: rawBytes, pinned: pinned, change: change,
            createdAt: Date(timeIntervalSince1970: createdAtMs / 1000.0)
        )
    }
}

private struct WireArtifactDetailPayload: Decodable {
    let artifact: WireArtifactRecord
    let versions: [WireArtifactVersionRecord]
}

private struct WireArtifactWritePayload: Decodable {
    let artifact: WireArtifactRecord
    let version: WireArtifactVersionRecord
}

private struct WireArtifactTextPayload: Decodable {
    let artifact: WireArtifactRecord
    let version: WireArtifactVersionRecord
    let text: String
}

/// Live `GoatArtifactsClientProtocol` backed by canonical `goat2-contracts` artifact RPCs and
/// Rust `ArtifactStoreHandle` (`GoatArtifactRustStore`). Strictly 1-hop (`PhoneFramePolicy::LocalUiOnly`).
extension LiveGoatCoreClient: GoatArtifactsClientProtocol {
    private static let artifactListPageLimit = 100
    private static let artifactListMaxPages = 20
    private static let artifactCacheIOQueue = DispatchQueue(
        label: "si.goat.native.artifacts-cache-io",
        qos: .userInitiated
    )

    private static func nowMs() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    private func ensureArtifactPersistentBackendAttached() {
        #if canImport(GoatClientCore)
        if let uniBridge = bridge as? UniFFINativeClientBridge {
            GoatArtifactRustStore.shared.attachPersistentBackend(
                RustCacheShellArtifactKVBackend(shellCache: uniBridge.shellCache),
                owner: uniBridge
            )
        }
        #endif
    }

    @discardableResult
    private func runArtifactCacheIO<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
        await withCheckedContinuation { continuation in
            Self.artifactCacheIOQueue.async {
                continuation.resume(returning: work())
            }
        }
    }

    private func resolveOfflineArtifactEnvironmentID(for machineID: String) -> String {
        let trimmed = machineID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return trimmed }
        return lock.withLock {
            if pairedMachines[trimmed] != nil { return trimmed }
            return pairedMachines.values.first(where: { $0.nodeID == trimmed })?.environmentID ?? trimmed
        }
    }

    public func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        var records: [ArtifactRecord] = []
        var cursor: String?
        var seenCursors = Set<String>()
        var complete = false
        for _ in 0..<Self.artifactListMaxPages {
            var params: [String: Any] = ["limit": Self.artifactListPageLimit]
            if let cursor { params["cursor"] = cursor }
            let root = try await performArtifactRPC(environmentID: envID, method: "artifact_list", params: params)
            guard let listObj = root["artifactList"] as? [String: Any],
                  let rawArtifacts = listObj["artifacts"] as? [[String: Any]] else {
                throw ArtifactsClientError.badAnswer
            }
            for entry in rawArtifacts {
                guard let record = Self.decodeRecord(entry) else { throw ArtifactsClientError.badAnswer }
                records.append(record)
            }
            let next = (listObj["nextCursor"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if next.isEmpty {
                complete = true
                break
            }
            if !seenCursors.insert(next).inserted { break }
            cursor = next
        }
        let capturedRecords = records
        let isComplete = complete
        let ts = Self.nowMs()
        await runArtifactCacheIO {
            GoatArtifactRustStore.shared.applyListSnapshot(
                environmentID: envID, records: capturedRecords, complete: isComplete, nowMs: ts
            )
        }
        return records
    }

    public func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        let root = try await performArtifactRPC(environmentID: envID, method: "artifact_get", params: ["artifactId": id], artifactIDForEviction: id)
        return try await parseAndCacheDetail(root, environmentID: envID)
    }

    public func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard version > 0 else { throw ArtifactsClientError.badAnswer }
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_read_text", params: ["artifactId": id, "version": version], artifactIDForEviction: id
        )
        guard let textObj = root["artifactText"],
              let wire: WireArtifactTextPayload = Self.decodeWire(textObj),
              let artifact = wire.artifact.toModel(),
              let versionRecord = wire.version.toModel() else {
            throw ArtifactsClientError.badAnswer
        }
        let ts = Self.nowMs()
        let text = wire.text
        await runArtifactCacheIO {
            GoatArtifactRustStore.shared.putText(
                environmentID: envID, artifactID: artifact.artifactId, versionID: versionRecord.versionId,
                contentSha256: versionRecord.contentSha256, text: text, nowMs: ts
            )
        }
        return ArtifactText(artifact: artifact, version: versionRecord, text: text)
    }

    public func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard version > 0 else { throw ArtifactsClientError.badAnswer }
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_set_pinned",
            params: ["artifactId": id, "version": version, "pinned": pinned],
            artifactIDForEviction: id
        )
        return try await parseAndCacheDetail(root, environmentID: envID)
    }

    public func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_rename", params: ["artifactId": id, "title": title],
            artifactIDForEviction: id
        )
        return try await parseAndCacheDetail(root, environmentID: envID)
    }

    public func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_set_starred", params: ["artifactId": id, "starred": starred],
            artifactIDForEviction: id
        )
        return try await parseAndCacheDetail(root, environmentID: envID)
    }

    public func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard expectedVersion > 0 else { throw ArtifactsClientError.badAnswer }
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_delete",
            params: ["artifactId": id, "expectedVersion": expectedVersion],
            artifactIDForEviction: id
        )
        guard let deletedObj = root["artifactDeleted"] as? [String: Any],
              let artifactRaw = deletedObj["artifact"] as? [String: Any],
              Self.decodeRecord(artifactRaw) != nil else {
            throw ArtifactsClientError.badAnswer
        }
        await runArtifactCacheIO {
            _ = GoatArtifactRustStore.shared.removeArtifact(environmentID: envID, artifactID: id)
        }
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(for: self, environmentID: envID)
    }

    public func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard version > 0, expectedVersion > 0 else { throw ArtifactsClientError.badAnswer }
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_restore",
            params: ["artifactId": id, "version": version, "expectedVersion": expectedVersion],
            artifactIDForEviction: id
        )
        let write = try Self.parseArtifactWrite(from: root)
        let ts = Self.nowMs()
        await runArtifactCacheIO {
            _ = GoatArtifactRustStore.shared.upsertCachedRecord(environmentID: envID, record: write.artifact, nowMs: ts)
        }
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(for: self, environmentID: envID)
        return write
    }

    public func createArtifact(
        machineID: String, title: String, kind: String, text: String, projectID: String? = nil, threadID: String? = nil
    ) async throws -> ArtifactWrite {
        try await createArtifact(machineID: machineID, title: title, kind: kind, text: text, projectID: projectID, threadID: threadID, requestKey: UUID().uuidString)
    }

    public func createArtifact(
        machineID: String, title: String, kind: String, text: String, projectID: String?, threadID: String?, requestKey: String
    ) async throws -> ArtifactWrite {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let trimmedTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedKind = kind.trimmingCharacters(in: .whitespacesAndNewlines)
        guard ArtifactsModel.isValidTitle(trimmedTitle), !trimmedKind.isEmpty else {
            throw ArtifactsClientError.badAnswer
        }
        var params: [String: Any] = ["title": trimmedTitle, "kind": trimmedKind, "text": text]
        if let projectID = projectID?.trimmingCharacters(in: .whitespacesAndNewlines), !projectID.isEmpty {
            params["projectId"] = projectID
        }
        if let threadID = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !threadID.isEmpty {
            params["threadId"] = HostScopedThreadID.rawThreadID(from: threadID)
        }
        let root = try await performArtifactRPC(environmentID: envID, method: "artifact_create", params: params, requestKey: requestKey)
        let result = try Self.parseArtifactWrite(from: root)
        let ts = Self.nowMs()
        await runArtifactCacheIO {
            _ = GoatArtifactRustStore.shared.upsertCachedRecord(environmentID: envID, record: result.artifact, nowMs: ts)
            _ = GoatArtifactRustStore.shared.putText(
                environmentID: envID, artifactID: result.artifact.artifactId, versionID: result.version.versionId,
                contentSha256: result.version.contentSha256, text: text, nowMs: ts
            )
        }
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(for: self, environmentID: envID)
        return result
    }

    public func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String) async throws -> ArtifactWrite {
        try await updateArtifact(machineID: machineID, artifactID: artifactID, expectedVersion: expectedVersion, text: text, requestKey: UUID().uuidString)
    }

    public func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String, requestKey: String) async throws -> ArtifactWrite {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard expectedVersion > 0 else { throw ArtifactsClientError.badAnswer }
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_update",
            params: ["artifactId": id, "expectedVersion": expectedVersion, "text": text],
            artifactIDForEviction: id, requestKey: requestKey
        )
        let result = try Self.parseArtifactWrite(from: root)
        let ts = Self.nowMs()
        await runArtifactCacheIO {
            _ = GoatArtifactRustStore.shared.upsertCachedRecord(environmentID: envID, record: result.artifact, nowMs: ts)
            _ = GoatArtifactRustStore.shared.putText(
                environmentID: envID, artifactID: result.artifact.artifactId, versionID: result.version.versionId,
                contentSha256: result.version.contentSha256, text: text, nowMs: ts
            )
        }
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(for: self, environmentID: envID)
        return result
    }

    public func promoteArtifact(
        machineID: String, threadID: String, path: String, title: String? = nil, kind: String? = nil
    ) async throws -> ArtifactWrite {
        ensureArtifactPersistentBackendAttached()
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID.trimmingCharacters(in: .whitespacesAndNewlines))
        let trimmedPath = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawThreadID.isEmpty, !trimmedPath.isEmpty else { throw ArtifactsClientError.badAnswer }
        var params: [String: Any] = ["threadId": rawThreadID, "path": trimmedPath]
        if let title = title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty { params["title"] = title }
        if let kind = kind?.trimmingCharacters(in: .whitespacesAndNewlines), !kind.isEmpty { params["kind"] = kind }
        let root = try await performArtifactRPC(environmentID: envID, method: "artifact_promote", params: params)
        let result = try Self.parseArtifactWrite(from: root)
        let ts = Self.nowMs()
        await runArtifactCacheIO {
            _ = GoatArtifactRustStore.shared.upsertCachedRecord(environmentID: envID, record: result.artifact, nowMs: ts)
        }
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(for: self, environmentID: envID)
        return result
    }

    public func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
        guard let envID = try? resolveDirectlyPairedArtifactEnvironment(for: machineID) else {
            return AsyncStream { $0.finish() }
        }
        return openLiveSubscriptionStream(
            environmentID: envID, subscribeType: "subscribe_artifacts", subIDPrefix: "sub-artifacts",
            acceptedFrameTypes: ["artifact_updated", "artifact_changed"]
        ) { [weak self] env, _, _, root, rawJSON in
            guard let self,
                  let artifactRaw = root["artifact"] as? [String: Any],
                  let record = Self.decodeRecord(artifactRaw) else { return nil }
            let deleted = (root["deleted"] as? Bool) ?? false
            self.ensureArtifactPersistentBackendAttached()
            let ts = Self.nowMs()
            let nextRustEpoch = UInt64(max(0, GoatArtifactRustStore.shared.bumpInMemoryEpoch(for: env)))
            Self.artifactCacheIOQueue.async {
                if deleted {
                    _ = GoatArtifactRustStore.shared.removeArtifact(environmentID: env, artifactID: record.artifactId)
                } else {
                    _ = GoatArtifactRustStore.shared.upsertCachedRecord(environmentID: env, record: record, nowMs: ts)
                    _ = GoatArtifactRustStore.shared.applyChangedEvent(
                        environmentID: env, rawEventJSON: rawJSON, nowMs: ts
                    )
                }
            }
            let hubEpoch = LiveSubscriptionHub.shared.bumpArtifactEpoch(for: self, environmentID: env)
            return ArtifactChangeEvent(
                machineID: env,
                artifact: record,
                deleted: deleted,
                cacheEpoch: max(hubEpoch, nextRustEpoch)
            )
        }
    }

    public func artifactCacheEpoch(machineID: String) -> UInt64 {
        let env = (try? resolveDirectlyPairedArtifactEnvironment(for: machineID))
            ?? machineID.trimmingCharacters(in: .whitespacesAndNewlines)
        let hubEpoch = LiveSubscriptionHub.shared.artifactEpoch(for: self, environmentID: env)
        let rustEpoch = UInt64(max(0, GoatArtifactRustStore.shared.epoch(for: env)))
        return max(hubEpoch, rustEpoch)
    }

    public func cachedArtifactsList(machineID: String) async -> (records: [ArtifactRecord], savedAt: Date)? {
        ensureArtifactPersistentBackendAttached()
        let envID = resolveOfflineArtifactEnvironmentID(for: machineID)
        guard !envID.isEmpty else { return nil }
        return await withCheckedContinuation { continuation in
            Self.artifactCacheIOQueue.async {
                continuation.resume(returning: GoatArtifactRustStore.shared.cachedList(environmentID: envID, nowMs: Self.nowMs()))
            }
        }
    }

    public func cachedArtifactDetail(machineID: String, artifactID: String) async -> (detail: ArtifactDetail, savedAt: Date)? {
        ensureArtifactPersistentBackendAttached()
        let envID = resolveOfflineArtifactEnvironmentID(for: machineID)
        let id = artifactID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !envID.isEmpty, !id.isEmpty else { return nil }
        return await withCheckedContinuation { continuation in
            Self.artifactCacheIOQueue.async {
                continuation.resume(returning: GoatArtifactRustStore.shared.cachedDetail(environmentID: envID, artifactID: id, nowMs: Self.nowMs()))
            }
        }
    }

    public func cachedArtifactText(
        machineID: String,
        artifactID: String,
        versionID: String,
        contentSha256: String
    ) async -> (text: String, savedAt: Date)? {
        ensureArtifactPersistentBackendAttached()
        let envID = resolveOfflineArtifactEnvironmentID(for: machineID)
        let id = artifactID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !envID.isEmpty, !id.isEmpty else { return nil }
        return await withCheckedContinuation { continuation in
            Self.artifactCacheIOQueue.async {
                continuation.resume(returning: GoatArtifactRustStore.shared.cachedTextEntry(
                    environmentID: envID, artifactID: id, versionID: versionID, contentSha256: contentSha256, nowMs: Self.nowMs()
                ))
            }
        }
    }

    public func cachedPinnedArtifactIDs(machineID: String, records: [ArtifactRecord]) async -> Set<String> {
        ensureArtifactPersistentBackendAttached()
        let envID = resolveOfflineArtifactEnvironmentID(for: machineID)
        guard !envID.isEmpty, !records.isEmpty else { return [] }
        return await runArtifactCacheIO {
            GoatArtifactRustStore.shared.cachedPinnedIDs(environmentID: envID, records: records, nowMs: Self.nowMs())
        }
    }

    public func clearCachedArtifacts(machineID: String) async {
        ensureArtifactPersistentBackendAttached()
        let envID = resolveOfflineArtifactEnvironmentID(for: machineID)
        guard !envID.isEmpty else { return }
        await runArtifactCacheIO {
            _ = GoatArtifactRustStore.shared.clearEnvironment(environmentID: envID)
        }
    }

    public func removeCachedArtifact(machineID: String, artifactID: String) async {
        ensureArtifactPersistentBackendAttached()
        let envID = resolveOfflineArtifactEnvironmentID(for: machineID)
        let id = artifactID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !envID.isEmpty, !id.isEmpty else { return }
        await runArtifactCacheIO {
            _ = GoatArtifactRustStore.shared.removeArtifact(environmentID: envID, artifactID: id)
        }
    }

    // MARK: - Transport & Wire Decoders

    private func resolveDirectlyPairedArtifactEnvironment(for machineID: String) throws -> String {
        let trimmed = machineID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw ArtifactsClientError.notConnected }
        let resolved: String? = lock.withLock {
            let envID = pairedMachines[trimmed] != nil
                ? trimmed
                : pairedMachines.values.first(where: { $0.nodeID == trimmed })?.environmentID
            guard let envID, socketIDByEnv[envID] != nil, !revokedEnvIDs.contains(envID) else { return nil }
            return envID
        }
        guard let resolved else { throw ArtifactsClientError.notConnected }
        return resolved
    }

    private func performArtifactRPC(
        environmentID: String,
        method: String,
        params: [String: Any],
        artifactIDForEviction: String? = nil,
        requestKey: String = UUID().uuidString
    ) async throws -> [String: Any] {
        let raw: String?
        do {
            raw = try await performCanonicalRPC(
                environmentID: environmentID, method: method,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: requestKey
            )
        } catch GoatCoreError.environmentOffline {
            throw ArtifactsClientError.notConnected
        } catch let error as ArtifactsClientError {
            await evictCacheIfTerminalError(error, environmentID: environmentID, artifactID: artifactIDForEviction)
            throw error
        } catch {
            let classified = ArtifactsClientError.classify(error)
            await evictCacheIfTerminalError(classified, environmentID: environmentID, artifactID: artifactIDForEviction)
            throw classified
        }
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { throw ArtifactsClientError.badAnswer }
        return root
    }

    private func evictCacheIfTerminalError(
        _ error: ArtifactsClientError,
        environmentID: String,
        artifactID: String?
    ) async {
        switch error {
        case .denied:
            await runArtifactCacheIO {
                _ = GoatArtifactRustStore.shared.clearEnvironment(environmentID: environmentID)
            }
        case .notFound:
            if let artifactID, !artifactID.isEmpty {
                await runArtifactCacheIO {
                    _ = GoatArtifactRustStore.shared.removeArtifact(environmentID: environmentID, artifactID: artifactID)
                }
            }
        default:
            break
        }
    }

    private static func validatedArtifactID(_ raw: String) throws -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw ArtifactsClientError.badAnswer }
        return trimmed
    }

    private static func decodeWire<T: Decodable>(_ obj: Any) -> T? {
        guard JSONSerialization.isValidJSONObject(obj),
              let data = try? JSONSerialization.data(withJSONObject: obj) else { return nil }
        return try? JSONDecoder().decode(T.self, from: data)
    }

    private static func decodeRecord(_ dict: [String: Any]) -> ArtifactRecord? {
        (decodeWire(dict) as WireArtifactRecord?)?.toModel()
    }

    private func parseAndCacheDetail(_ root: [String: Any], environmentID: String) async throws -> ArtifactDetail {
        guard let detailObj = root["artifactDetail"],
              let wire: WireArtifactDetailPayload = Self.decodeWire(detailObj),
              let artifact = wire.artifact.toModel() else {
            throw ArtifactsClientError.badAnswer
        }
        let versions = try wire.versions.map { v -> ArtifactVersionRecord in
            guard let model = v.toModel() else { throw ArtifactsClientError.badAnswer }
            return model
        }
        let detail = ArtifactDetail(artifact: artifact, versions: versions)
        let ts = Self.nowMs()
        let rawDetailJSON: String? = (JSONSerialization.isValidJSONObject(detailObj)
            ? (try? JSONSerialization.data(withJSONObject: detailObj)).flatMap { String(data: $0, encoding: .utf8) }
            : nil)
        await runArtifactCacheIO {
            GoatArtifactRustStore.shared.applyDetailModel(environmentID: environmentID, detail: detail, nowMs: ts)
            _ = GoatArtifactRustStore.shared.upsertCachedRecord(environmentID: environmentID, record: detail.artifact, nowMs: ts)
            if let rawDetailJSON {
                _ = GoatArtifactRustStore.shared.applyDetailSnapshot(environmentID: environmentID, rawDetailJSON: rawDetailJSON, nowMs: ts)
            }
        }
        return detail
    }

    private static func parseArtifactWrite(from root: [String: Any]) throws -> ArtifactWrite {
        guard let writeObj = root["artifactWrite"],
              let wire: WireArtifactWritePayload = decodeWire(writeObj),
              let artifact = wire.artifact.toModel(),
              let versionRecord = wire.version.toModel() else {
            throw ArtifactsClientError.badAnswer
        }
        return ArtifactWrite(artifact: artifact, version: versionRecord)
    }
}

extension CutoverGatedGoatCoreClient {
    private func artifactsBackend(_ underlying: any GoatCoreClientProtocol) throws -> any GoatArtifactsClientProtocol {
        guard let client = underlying as? any GoatArtifactsClientProtocol else { throw ArtifactsClientError.unavailable }
        return client
    }
    public func createArtifact(machineID: String, title: String, kind: String, text: String, projectID: String?, threadID: String?) async throws -> ArtifactWrite {
        try await gated("creating artifact") { try await self.artifactsBackend($0).createArtifact(machineID: machineID, title: title, kind: kind, text: text, projectID: projectID, threadID: threadID) }
    }
    public func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String) async throws -> ArtifactWrite {
        try await gated("updating artifact") { try await self.artifactsBackend($0).updateArtifact(machineID: machineID, artifactID: artifactID, expectedVersion: expectedVersion, text: text) }
    }
    public func createArtifact(machineID: String, title: String, kind: String, text: String, projectID: String?, threadID: String?, requestKey: String) async throws -> ArtifactWrite {
        try await gated("creating artifact") { try await self.artifactsBackend($0).createArtifact(machineID: machineID, title: title, kind: kind, text: text, projectID: projectID, threadID: threadID, requestKey: requestKey) }
    }
    public func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String, requestKey: String) async throws -> ArtifactWrite {
        try await gated("updating artifact") { try await self.artifactsBackend($0).updateArtifact(machineID: machineID, artifactID: artifactID, expectedVersion: expectedVersion, text: text, requestKey: requestKey) }
    }
    public func promoteArtifact(machineID: String, threadID: String, path: String, title: String?, kind: String?) async throws -> ArtifactWrite {
        try await gated("promoting artifact") { try await self.artifactsBackend($0).promoteArtifact(machineID: machineID, threadID: threadID, path: path, title: title, kind: kind) }
    }
    public func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
        (underlying as? any GoatArtifactsClientProtocol)?.subscribeArtifactChanges(machineID: machineID) ?? AsyncStream { $0.finish() }
    }
    public func artifactCacheEpoch(machineID: String) -> UInt64 {
        (underlying as? any GoatArtifactsClientProtocol)?.artifactCacheEpoch(machineID: machineID) ?? 0
    }
    public func cachedArtifactsList(machineID: String) async -> (records: [ArtifactRecord], savedAt: Date)? {
        guard let client = (try? await forwardingTarget(operation: "reading cached artifacts")) as? any GoatArtifactsClientProtocol else { return nil }
        return await client.cachedArtifactsList(machineID: machineID)
    }
    public func cachedArtifactDetail(machineID: String, artifactID: String) async -> (detail: ArtifactDetail, savedAt: Date)? {
        guard let client = (try? await forwardingTarget(operation: "reading cached artifact detail")) as? any GoatArtifactsClientProtocol else { return nil }
        return await client.cachedArtifactDetail(machineID: machineID, artifactID: artifactID)
    }
    public func cachedArtifactText(machineID: String, artifactID: String, versionID: String, contentSha256: String) async -> (text: String, savedAt: Date)? {
        guard let client = (try? await forwardingTarget(operation: "reading cached artifact text")) as? any GoatArtifactsClientProtocol else { return nil }
        return await client.cachedArtifactText(machineID: machineID, artifactID: artifactID, versionID: versionID, contentSha256: contentSha256)
    }
    public func cachedPinnedArtifactIDs(machineID: String, records: [ArtifactRecord]) async -> Set<String> {
        guard let client = (try? await forwardingTarget(operation: "reading cached artifact pins")) as? any GoatArtifactsClientProtocol else { return [] }
        return await client.cachedPinnedArtifactIDs(machineID: machineID, records: records)
    }
    public func clearCachedArtifacts(machineID: String) async {
        guard let client = (try? await forwardingTarget(operation: "clearing cached artifacts")) as? any GoatArtifactsClientProtocol else { return }
        await client.clearCachedArtifacts(machineID: machineID)
    }
    public func removeCachedArtifact(machineID: String, artifactID: String) async {
        guard let client = (try? await forwardingTarget(operation: "removing cached artifact")) as? any GoatArtifactsClientProtocol else { return }
        await client.removeCachedArtifact(machineID: machineID, artifactID: artifactID)
    }
}

extension DeferredLiveGoatCoreClient {
    private func artifactsBackend() throws -> any GoatArtifactsClientProtocol {
        guard let client = resolveForPenPairing() as? any GoatArtifactsClientProtocol else { throw ArtifactsClientError.unavailable }
        return client
    }
    func createArtifact(machineID: String, title: String, kind: String, text: String, projectID: String?, threadID: String?) async throws -> ArtifactWrite {
        try await artifactsBackend().createArtifact(machineID: machineID, title: title, kind: kind, text: text, projectID: projectID, threadID: threadID)
    }
    func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String) async throws -> ArtifactWrite {
        try await artifactsBackend().updateArtifact(machineID: machineID, artifactID: artifactID, expectedVersion: expectedVersion, text: text)
    }
    func createArtifact(machineID: String, title: String, kind: String, text: String, projectID: String?, threadID: String?, requestKey: String) async throws -> ArtifactWrite {
        try await artifactsBackend().createArtifact(machineID: machineID, title: title, kind: kind, text: text, projectID: projectID, threadID: threadID, requestKey: requestKey)
    }
    func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String, requestKey: String) async throws -> ArtifactWrite {
        try await artifactsBackend().updateArtifact(machineID: machineID, artifactID: artifactID, expectedVersion: expectedVersion, text: text, requestKey: requestKey)
    }
    func promoteArtifact(machineID: String, threadID: String, path: String, title: String?, kind: String?) async throws -> ArtifactWrite {
        try await artifactsBackend().promoteArtifact(machineID: machineID, threadID: threadID, path: path, title: title, kind: kind)
    }
    func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
        (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.subscribeArtifactChanges(machineID: machineID) ?? AsyncStream { $0.finish() }
    }
    func artifactCacheEpoch(machineID: String) -> UInt64 {
        (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.artifactCacheEpoch(machineID: machineID) ?? 0
    }
    func cachedArtifactsList(machineID: String) async -> (records: [ArtifactRecord], savedAt: Date)? {
        await (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.cachedArtifactsList(machineID: machineID)
    }
    func cachedArtifactDetail(machineID: String, artifactID: String) async -> (detail: ArtifactDetail, savedAt: Date)? {
        await (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.cachedArtifactDetail(machineID: machineID, artifactID: artifactID)
    }
    func cachedArtifactText(machineID: String, artifactID: String, versionID: String, contentSha256: String) async -> (text: String, savedAt: Date)? {
        await (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.cachedArtifactText(machineID: machineID, artifactID: artifactID, versionID: versionID, contentSha256: contentSha256)
    }
    func cachedPinnedArtifactIDs(machineID: String, records: [ArtifactRecord]) async -> Set<String> {
        await (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.cachedPinnedArtifactIDs(machineID: machineID, records: records) ?? []
    }
    func clearCachedArtifacts(machineID: String) async {
        await (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.clearCachedArtifacts(machineID: machineID)
    }
    func removeCachedArtifact(machineID: String, artifactID: String) async {
        await (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.removeCachedArtifact(machineID: machineID, artifactID: artifactID)
    }
}
