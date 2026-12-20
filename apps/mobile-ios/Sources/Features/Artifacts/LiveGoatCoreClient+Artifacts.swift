import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Thread-safe Rust `ArtifactStoreHandle` bridge (`MIG-18` + `PAR-10`) owning per-environment
/// invalidation epochs, versioned text cache, live change reconciliation, and turn-artifact projection.
public final class GoatArtifactRustStore: @unchecked Sendable {
    public static let shared = GoatArtifactRustStore()

    private let lock = NSLock()
    private var epochByEnv: [String: Int64] = [:]
    private var textCache: [String: String] = [:]
    #if canImport(GoatClientCore)
    private let handle = GoatClientCore.ArtifactStoreHandle()
    #endif

    public init() {}

    public func epoch(for environmentID: String) -> Int64 {
        #if canImport(GoatClientCore)
        if let e = try? handle.epochForEnvironment(environmentId: environmentID) { return e }
        #endif
        return lock.withLock { epochByEnv[environmentID] ?? 0 }
    }

    @discardableResult
    public func applyListSnapshot(
        environmentID: String,
        records: [ArtifactRecord],
        complete: Bool,
        nowMs: Int64
    ) -> Int64 {
        #if canImport(GoatClientCore)
        let payload = records.map(Self.wireRecordDict)
        if let data = try? JSONSerialization.data(withJSONObject: payload),
           let json = String(data: data, encoding: .utf8),
           let env = try? handle.applyListSnapshotJson(
               environmentId: environmentID, recordsJson: json, complete: complete, nowMs: nowMs
           ) {
            return env.epoch
        }
        #endif
        return lock.withLock {
            let next = (epochByEnv[environmentID] ?? 0) + 1
            epochByEnv[environmentID] = next
            return next
        }
    }

    @discardableResult
    public func applyDetailSnapshot(environmentID: String, rawDetailJSON: String, nowMs: Int64) -> Int64 {
        #if canImport(GoatClientCore)
        if let env = try? handle.applyDetailSnapshotJson(
            environmentId: environmentID, detailJson: rawDetailJSON, nowMs: nowMs
        ) {
            return env.epoch
        }
        #endif
        return lock.withLock {
            let next = (epochByEnv[environmentID] ?? 0) + 1
            epochByEnv[environmentID] = next
            return next
        }
    }

    @discardableResult
    public func applyChangedEvent(environmentID: String, rawEventJSON: String, nowMs: Int64) -> Int64 {
        #if canImport(GoatClientCore)
        if let env = try? handle.applyArtifactChangedEvent(
            environmentId: environmentID, eventJson: rawEventJSON, nowMs: nowMs
        ) {
            return env.epoch
        }
        #endif
        return lock.withLock {
            let next = (epochByEnv[environmentID] ?? 0) + 1
            epochByEnv[environmentID] = next
            return next
        }
    }

    @discardableResult
    public func putText(
        environmentID: String,
        artifactID: String,
        versionID: String,
        contentSha256: String,
        text: String,
        nowMs: Int64
    ) -> Bool {
        #if canImport(GoatClientCore)
        if let ok = try? handle.putText(
            environmentId: environmentID, artifactId: artifactID, versionId: versionID,
            contentSha256: contentSha256, text: text, nowMs: nowMs
        ) {
            return ok
        }
        #endif
        let key = "\(environmentID)\u{0}\(artifactID)\u{0}\(versionID)\u{0}\(contentSha256)"
        lock.withLock { textCache[key] = text }
        return true
    }

    public func cachedText(
        environmentID: String,
        artifactID: String,
        versionID: String,
        contentSha256: String
    ) -> String? {
        #if canImport(GoatClientCore)
        if let env = try? handle.getTextEnvelope(
            environmentId: environmentID, artifactId: artifactID,
            versionId: versionID, contentSha256: contentSha256
        ), let data = env.payloadJson.data(using: .utf8),
           let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let text = obj["text"] as? String {
            return text
        }
        #endif
        let key = "\(environmentID)\u{0}\(artifactID)\u{0}\(versionID)\u{0}\(contentSha256)"
        return lock.withLock { textCache[key] }
    }

    @discardableResult
    public func removeArtifact(environmentID: String, artifactID: String) -> Int64 {
        #if canImport(GoatClientCore)
        if let epoch = try? handle.removeArtifact(environmentId: environmentID, artifactId: artifactID) {
            return epoch
        }
        #endif
        let prefix = "\(environmentID)\u{0}\(artifactID)\u{0}"
        return lock.withLock {
            textCache = textCache.filter { !$0.key.hasPrefix(prefix) }
            let next = (epochByEnv[environmentID] ?? 0) + 1
            epochByEnv[environmentID] = next
            return next
        }
    }

    public func projectTurnArtifactJSON(
        toolName: String,
        inputJSON: String,
        outputJSON: String,
        sourceItemID: String
    ) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.projectTurnArtifactEnvelope(
            toolName: toolName, inputJson: inputJSON, outputJson: outputJSON, sourceItemId: sourceItemID
        ))?.payloadJson
        #else
        _ = (toolName, inputJSON, outputJSON, sourceItemID)
        return nil
        #endif
    }

    #if canImport(GoatClientCore)
    private static func wireRecordDict(_ r: ArtifactRecord) -> [String: Any] {
        var d: [String: Any] = [
            "artifactId": r.artifactId,
            "title": r.title,
            "kind": r.kind,
            "latestVersion": r.latestVersion,
            "latestVersionId": r.latestVersionId,
            "createdAtMs": Int64(r.createdAt.timeIntervalSince1970 * 1000),
            "updatedAtMs": Int64(r.updatedAt.timeIntervalSince1970 * 1000),
            "starred": r.starred,
            "pinnedCount": r.pinnedCount ?? 0,
        ]
        if let vc = r.versionCount { d["versionCount"] = vc }
        return d
    }
    #endif
}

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

    private static func nowMs() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    public func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        var records: [ArtifactRecord] = []
        var cursor: String?
        var seenCursors = Set<String>()
        var complete = true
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
            if next.isEmpty { break }
            if !seenCursors.insert(next).inserted { complete = false; break }
            cursor = next
        }
        GoatArtifactRustStore.shared.applyListSnapshot(environmentID: envID, records: records, complete: complete, nowMs: Self.nowMs())
        return records
    }

    public func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        let root = try await performArtifactRPC(environmentID: envID, method: "artifact_get", params: ["artifactId": id])
        return try Self.parseAndCacheDetail(root, environmentID: envID)
    }

    public func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard version > 0 else { throw ArtifactsClientError.badAnswer }
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_read_text", params: ["artifactId": id, "version": version]
        )
        guard let textObj = root["artifactText"],
              let wire: WireArtifactTextPayload = Self.decodeWire(textObj),
              let artifact = wire.artifact.toModel(),
              let versionRecord = wire.version.toModel() else {
            throw ArtifactsClientError.badAnswer
        }
        GoatArtifactRustStore.shared.putText(
            environmentID: envID, artifactID: artifact.artifactId, versionID: versionRecord.versionId,
            contentSha256: versionRecord.contentSha256, text: wire.text, nowMs: Self.nowMs()
        )
        return ArtifactText(artifact: artifact, version: versionRecord, text: wire.text)
    }

    public func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard version > 0 else { throw ArtifactsClientError.badAnswer }
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_set_pinned",
            params: ["artifactId": id, "version": version, "pinned": pinned]
        )
        return try Self.parseAndCacheDetail(root, environmentID: envID)
    }

    public func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_rename", params: ["artifactId": id, "title": title]
        )
        return try Self.parseAndCacheDetail(root, environmentID: envID)
    }

    public func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_set_starred", params: ["artifactId": id, "starred": starred]
        )
        return try Self.parseAndCacheDetail(root, environmentID: envID)
    }

    public func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard expectedVersion > 0 else { throw ArtifactsClientError.badAnswer }
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_delete",
            params: ["artifactId": id, "expectedVersion": expectedVersion]
        )
        guard let deletedObj = root["artifactDeleted"] as? [String: Any],
              let artifactRaw = deletedObj["artifact"] as? [String: Any],
              Self.decodeRecord(artifactRaw) != nil else {
            throw ArtifactsClientError.badAnswer
        }
        GoatArtifactRustStore.shared.removeArtifact(environmentID: envID, artifactID: id)
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(for: self, environmentID: envID)
    }

    public func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard version > 0, expectedVersion > 0 else { throw ArtifactsClientError.badAnswer }
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_restore",
            params: ["artifactId": id, "version": version, "expectedVersion": expectedVersion]
        )
        let write = try Self.parseArtifactWrite(from: root)
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(for: self, environmentID: envID)
        return write
    }

    public func createArtifact(
        machineID: String, title: String, kind: String, text: String, projectID: String? = nil, threadID: String? = nil
    ) async throws -> ArtifactWrite {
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
        let root = try await performArtifactRPC(environmentID: envID, method: "artifact_create", params: params)
        let result = try Self.parseArtifactWrite(from: root)
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(for: self, environmentID: envID)
        return result
    }

    public func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String) async throws -> ArtifactWrite {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard expectedVersion > 0 else { throw ArtifactsClientError.badAnswer }
        let root = try await performArtifactRPC(
            environmentID: envID, method: "artifact_update",
            params: ["artifactId": id, "expectedVersion": expectedVersion, "text": text]
        )
        let result = try Self.parseArtifactWrite(from: root)
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(for: self, environmentID: envID)
        return result
    }

    public func promoteArtifact(
        machineID: String, threadID: String, path: String, title: String? = nil, kind: String? = nil
    ) async throws -> ArtifactWrite {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID.trimmingCharacters(in: .whitespacesAndNewlines))
        let trimmedPath = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawThreadID.isEmpty, !trimmedPath.isEmpty else { throw ArtifactsClientError.badAnswer }
        var params: [String: Any] = ["threadId": rawThreadID, "path": trimmedPath]
        if let title = title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty { params["title"] = title }
        if let kind = kind?.trimmingCharacters(in: .whitespacesAndNewlines), !kind.isEmpty { params["kind"] = kind }
        let root = try await performArtifactRPC(environmentID: envID, method: "artifact_promote", params: params)
        let result = try Self.parseArtifactWrite(from: root)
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
            let rustEpoch = GoatArtifactRustStore.shared.applyChangedEvent(
                environmentID: env, rawEventJSON: rawJSON, nowMs: Self.nowMs()
            )
            let hubEpoch = LiveSubscriptionHub.shared.artifactEpoch(for: self, environmentID: env)
            return ArtifactChangeEvent(
                machineID: env,
                artifact: record,
                deleted: (root["deleted"] as? Bool) ?? false,
                cacheEpoch: max(hubEpoch, UInt64(max(0, rustEpoch)))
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

    private func performArtifactRPC(environmentID: String, method: String, params: [String: Any]) async throws -> [String: Any] {
        let raw: String?
        do {
            raw = try await performCanonicalRPC(
                environmentID: environmentID, method: method,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
        } catch GoatCoreError.environmentOffline {
            throw ArtifactsClientError.notConnected
        } catch let error as ArtifactsClientError {
            throw error
        } catch {
            throw ArtifactsClientError.classify(error)
        }
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { throw ArtifactsClientError.badAnswer }
        return root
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

    private static func parseAndCacheDetail(_ root: [String: Any], environmentID: String) throws -> ArtifactDetail {
        guard let detailObj = root["artifactDetail"],
              let wire: WireArtifactDetailPayload = decodeWire(detailObj),
              let artifact = wire.artifact.toModel() else {
            throw ArtifactsClientError.badAnswer
        }
        let versions = try wire.versions.map { v -> ArtifactVersionRecord in
            guard let model = v.toModel() else { throw ArtifactsClientError.badAnswer }
            return model
        }
        if JSONSerialization.isValidJSONObject(detailObj),
           let data = try? JSONSerialization.data(withJSONObject: detailObj),
           let json = String(data: data, encoding: .utf8) {
            GoatArtifactRustStore.shared.applyDetailSnapshot(environmentID: environmentID, rawDetailJSON: json, nowMs: nowMs())
        }
        return ArtifactDetail(artifact: artifact, versions: versions)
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
    public func promoteArtifact(machineID: String, threadID: String, path: String, title: String?, kind: String?) async throws -> ArtifactWrite {
        try await gated("promoting artifact") { try await self.artifactsBackend($0).promoteArtifact(machineID: machineID, threadID: threadID, path: path, title: title, kind: kind) }
    }
    public func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
        (underlying as? any GoatArtifactsClientProtocol)?.subscribeArtifactChanges(machineID: machineID) ?? AsyncStream { $0.finish() }
    }
    public func artifactCacheEpoch(machineID: String) -> UInt64 {
        (underlying as? any GoatArtifactsClientProtocol)?.artifactCacheEpoch(machineID: machineID) ?? 0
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
    func promoteArtifact(machineID: String, threadID: String, path: String, title: String?, kind: String?) async throws -> ArtifactWrite {
        try await artifactsBackend().promoteArtifact(machineID: machineID, threadID: threadID, path: path, title: title, kind: kind)
    }
    func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
        (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.subscribeArtifactChanges(machineID: machineID) ?? AsyncStream { $0.finish() }
    }
    func artifactCacheEpoch(machineID: String) -> UInt64 {
        (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.artifactCacheEpoch(machineID: machineID) ?? 0
    }
}
