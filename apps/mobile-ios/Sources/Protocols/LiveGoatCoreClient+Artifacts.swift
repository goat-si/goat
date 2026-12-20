import Foundation

/// Live `GoatArtifactsClientProtocol` implementation for `LiveGoatCoreClient`, backed by canonical
/// `goat2-contracts` artifact RPCs (`artifact_list`, `artifact_get`, `artifact_read_text`,
/// `artifact_set_pinned`, `artifact_rename`, `artifact_set_starred`, `artifact_delete`,
/// `artifact_restore`), matching RN `apps/mobile/src/features/artifacts/artifactsClient.ts`.
///
/// Per `crates/goat2-host-ws/src/ws/phone_policy.rs:94-139`, every phone `artifact_*` frame is
/// strictly 1-hop (`machine` is `PhoneFramePolicy::LocalUiOnly`), so calls only target directly
/// paired machines (matched by either `environmentID` or `nodeID`) and never send `"machine"`.
extension LiveGoatCoreClient: GoatArtifactsClientProtocol {
    private static let artifactListPageLimit = 100
    private static let artifactListMaxPages = 20

    public func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        var records: [ArtifactRecord] = []
        var cursor: String? = nil
        var seenCursors = Set<String>()

        for _ in 0..<Self.artifactListMaxPages {
            var params: [String: Any] = ["limit": Self.artifactListPageLimit]
            if let cursor {
                params["cursor"] = cursor
            }
            let root = try await performArtifactRPC(
                environmentID: envID,
                method: "artifact_list",
                params: params
            )
            guard let listObj = root["artifactList"] as? [String: Any],
                  let rawArtifacts = listObj["artifacts"] as? [[String: Any]] else {
                throw ArtifactsClientError.badAnswer
            }
            for entry in rawArtifacts {
                guard let record = Self.parseArtifactRecord(entry) else {
                    throw ArtifactsClientError.badAnswer
                }
                records.append(record)
            }
            let nextCursor = (listObj["nextCursor"] as? String)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard let next = nextCursor, !next.isEmpty else {
                break
            }
            guard seenCursors.insert(next).inserted else {
                break
            }
            cursor = next
        }
        return records
    }

    public func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        let root = try await performArtifactRPC(
            environmentID: envID,
            method: "artifact_get",
            params: ["artifactId": id]
        )
        return try Self.parseArtifactDetail(from: root)
    }

    public func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard version > 0 else {
            throw ArtifactsClientError.badAnswer
        }
        let root = try await performArtifactRPC(
            environmentID: envID,
            method: "artifact_read_text",
            params: [
                "artifactId": id,
                "version": version,
            ]
        )
        guard let textObj = root["artifactText"] as? [String: Any],
              let artifactRaw = textObj["artifact"] as? [String: Any],
              let versionRaw = textObj["version"] as? [String: Any],
              let artifact = Self.parseArtifactRecord(artifactRaw),
              let versionRecord = Self.parseArtifactVersionRecord(versionRaw),
              let text = textObj["text"] as? String else {
            throw ArtifactsClientError.badAnswer
        }
        return ArtifactText(artifact: artifact, version: versionRecord, text: text)
    }

    public func setArtifactPinned(
        machineID: String,
        artifactID: String,
        version: Int,
        pinned: Bool
    ) async throws -> ArtifactDetail {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard version > 0 else {
            throw ArtifactsClientError.badAnswer
        }
        let root = try await performArtifactRPC(
            environmentID: envID,
            method: "artifact_set_pinned",
            params: [
                "artifactId": id,
                "version": version,
                "pinned": pinned,
            ]
        )
        return try Self.parseArtifactDetail(from: root)
    }

    public func renameArtifact(
        machineID: String,
        artifactID: String,
        title: String
    ) async throws -> ArtifactDetail {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        let root = try await performArtifactRPC(
            environmentID: envID,
            method: "artifact_rename",
            params: [
                "artifactId": id,
                "title": title,
            ]
        )
        return try Self.parseArtifactDetail(from: root)
    }

    public func setArtifactStarred(
        machineID: String,
        artifactID: String,
        starred: Bool
    ) async throws -> ArtifactDetail {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        let root = try await performArtifactRPC(
            environmentID: envID,
            method: "artifact_set_starred",
            params: [
                "artifactId": id,
                "starred": starred,
            ]
        )
        return try Self.parseArtifactDetail(from: root)
    }

    public func deleteArtifact(
        machineID: String,
        artifactID: String,
        expectedVersion: Int
    ) async throws {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard expectedVersion > 0 else {
            throw ArtifactsClientError.badAnswer
        }
        let root = try await performArtifactRPC(
            environmentID: envID,
            method: "artifact_delete",
            params: [
                "artifactId": id,
                "expectedVersion": expectedVersion,
            ]
        )
        guard let deletedObj = root["artifactDeleted"] as? [String: Any],
              let artifactRaw = deletedObj["artifact"] as? [String: Any],
              Self.parseArtifactRecord(artifactRaw) != nil else {
            throw ArtifactsClientError.badAnswer
        }
    }

    public func restoreArtifact(
        machineID: String,
        artifactID: String,
        version: Int,
        expectedVersion: Int
    ) async throws -> ArtifactWrite {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard version > 0, expectedVersion > 0 else {
            throw ArtifactsClientError.badAnswer
        }
        let root = try await performArtifactRPC(
            environmentID: envID,
            method: "artifact_restore",
            params: [
                "artifactId": id,
                "version": version,
                "expectedVersion": expectedVersion,
            ]
        )
        guard let writeObj = root["artifactWrite"] as? [String: Any],
              let artifactRaw = writeObj["artifact"] as? [String: Any],
              let versionRaw = writeObj["version"] as? [String: Any],
              let artifact = Self.parseArtifactRecord(artifactRaw),
              let versionRecord = Self.parseArtifactVersionRecord(versionRaw) else {
            throw ArtifactsClientError.badAnswer
        }
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(clientID: ObjectIdentifier(self), environmentID: envID)
        return ArtifactWrite(artifact: artifact, version: versionRecord)
    }

    // MARK: - PAR-10 Create, Update, Promote & Live Invalidation

    public func createArtifact(
        machineID: String,
        title: String,
        kind: String,
        text: String,
        projectID: String? = nil,
        threadID: String? = nil
    ) async throws -> ArtifactWrite {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let trimmedTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedKind = kind.trimmingCharacters(in: .whitespacesAndNewlines)
        guard ArtifactsModel.isValidTitle(trimmedTitle), !trimmedKind.isEmpty else {
            throw ArtifactsClientError.badAnswer
        }
        var params: [String: Any] = [
            "title": trimmedTitle,
            "kind": trimmedKind,
            "text": text,
        ]
        if let projectID = projectID?.trimmingCharacters(in: .whitespacesAndNewlines), !projectID.isEmpty {
            params["projectId"] = projectID
        }
        if let threadID = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !threadID.isEmpty {
            params["threadId"] = HostScopedThreadID.rawThreadID(from: threadID)
        }
        let root = try await performArtifactRPC(
            environmentID: envID,
            method: "artifact_create",
            params: params
        )
        let result = try Self.parseArtifactWrite(from: root)
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(clientID: ObjectIdentifier(self), environmentID: envID)
        return result
    }

    public func updateArtifact(
        machineID: String,
        artifactID: String,
        expectedVersion: Int,
        text: String
    ) async throws -> ArtifactWrite {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let id = try Self.validatedArtifactID(artifactID)
        guard expectedVersion > 0 else {
            throw ArtifactsClientError.badAnswer
        }
        let root = try await performArtifactRPC(
            environmentID: envID,
            method: "artifact_update",
            params: [
                "artifactId": id,
                "expectedVersion": expectedVersion,
                "text": text,
            ]
        )
        let result = try Self.parseArtifactWrite(from: root)
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(clientID: ObjectIdentifier(self), environmentID: envID)
        return result
    }

    public func promoteArtifact(
        machineID: String,
        threadID: String,
        path: String,
        title: String? = nil,
        kind: String? = nil
    ) async throws -> ArtifactWrite {
        let envID = try resolveDirectlyPairedArtifactEnvironment(for: machineID)
        let rawThreadID = HostScopedThreadID.rawThreadID(
            from: threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        )
        let trimmedPath = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawThreadID.isEmpty, !trimmedPath.isEmpty else {
            throw ArtifactsClientError.badAnswer
        }
        var params: [String: Any] = [
            "threadId": rawThreadID,
            "path": trimmedPath,
        ]
        if let title = title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty {
            params["title"] = title
        }
        if let kind = kind?.trimmingCharacters(in: .whitespacesAndNewlines), !kind.isEmpty {
            params["kind"] = kind
        }
        let root = try await performArtifactRPC(
            environmentID: envID,
            method: "artifact_promote",
            params: params
        )
        let result = try Self.parseArtifactWrite(from: root)
        _ = LiveSubscriptionHub.shared.bumpArtifactEpoch(clientID: ObjectIdentifier(self), environmentID: envID)
        return result
    }

    public func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
        guard let envID = try? resolveDirectlyPairedArtifactEnvironment(for: machineID) else {
            return AsyncStream { $0.finish() }
        }
        let clientID = ObjectIdentifier(self)
        return openLiveSubscriptionStream(
            environmentID: envID,
            subscribeType: "subscribe_artifacts",
            subIDPrefix: "sub-artifacts",
            acceptedFrameTypes: ["artifact_updated", "artifact_changed"]
        ) { env, _, _, root, _ in
            guard let artifactRaw = root["artifact"] as? [String: Any],
                  let record = Self.parseArtifactRecord(artifactRaw) else {
                return nil
            }
            let deleted = (root["deleted"] as? Bool) ?? false
            let epoch = LiveSubscriptionHub.shared.artifactEpoch(clientID: clientID, environmentID: env)
            return ArtifactChangeEvent(
                machineID: env,
                artifact: record,
                deleted: deleted,
                cacheEpoch: epoch
            )
        }
    }

    public func artifactCacheEpoch(machineID: String) -> UInt64 {
        let resolvedEnv = (try? resolveDirectlyPairedArtifactEnvironment(for: machineID))
            ?? machineID.trimmingCharacters(in: .whitespacesAndNewlines)
        return LiveSubscriptionHub.shared.artifactEpoch(clientID: ObjectIdentifier(self), environmentID: resolvedEnv)
    }

    private static func parseArtifactWrite(from root: [String: Any]) throws -> ArtifactWrite {
        guard let writeObj = root["artifactWrite"] as? [String: Any],
              let artifactRaw = writeObj["artifact"] as? [String: Any],
              let versionRaw = writeObj["version"] as? [String: Any],
              let artifact = parseArtifactRecord(artifactRaw),
              let versionRecord = parseArtifactVersionRecord(versionRaw) else {
            throw ArtifactsClientError.badAnswer
        }
        return ArtifactWrite(artifact: artifact, version: versionRecord)
    }

    // MARK: - Transport & Wire Decoders

    private func resolveDirectlyPairedArtifactEnvironment(for machineID: String) throws -> String {
        let trimmed = machineID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw ArtifactsClientError.notConnected
        }
        let resolvedEnvID: String? = lock.withLock {
            let envID: String?
            if pairedMachines[trimmed] != nil {
                envID = trimmed
            } else {
                envID = pairedMachines.values.first(where: { $0.nodeID == trimmed })?.environmentID
            }
            guard let envID,
                  socketIDByEnv[envID] != nil,
                  !revokedEnvIDs.contains(envID) else {
                return nil
            }
            return envID
        }
        guard let resolvedEnvID else {
            throw ArtifactsClientError.notConnected
        }
        return resolvedEnvID
    }

    private func performArtifactRPC(
        environmentID: String,
        method: String,
        params: [String: Any]
    ) async throws -> [String: Any] {
        let raw: String?
        do {
            raw = try await performCanonicalRPC(
                environmentID: environmentID,
                method: method,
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
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            throw ArtifactsClientError.badAnswer
        }
        return root
    }

    private static func validatedArtifactID(_ raw: String) throws -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw ArtifactsClientError.badAnswer
        }
        return trimmed
    }

    private static func parseArtifactDetail(from root: [String: Any]) throws -> ArtifactDetail {
        guard let detailObj = root["artifactDetail"] as? [String: Any],
              let artifactRaw = detailObj["artifact"] as? [String: Any],
              let artifact = parseArtifactRecord(artifactRaw),
              let rawVersions = detailObj["versions"] as? [[String: Any]] else {
            throw ArtifactsClientError.badAnswer
        }
        var versions: [ArtifactVersionRecord] = []
        versions.reserveCapacity(rawVersions.count)
        for entry in rawVersions {
            guard let version = parseArtifactVersionRecord(entry) else {
                throw ArtifactsClientError.badAnswer
            }
            versions.append(version)
        }
        return ArtifactDetail(artifact: artifact, versions: versions)
    }

    private static func parseArtifactRecord(_ dict: [String: Any]) -> ArtifactRecord? {
        guard let artifactID = nonEmptyString(dict["artifactId"]),
              let title = dict["title"] as? String,
              let kind = nonEmptyString(dict["kind"]),
              let latestVersion = parseInt(dict["latestVersion"]),
              let latestVersionID = nonEmptyString(dict["latestVersionId"]),
              let createdAtMs = parseDouble(dict["createdAtMs"]),
              let updatedAtMs = parseDouble(dict["updatedAtMs"]) else {
            return nil
        }
        return ArtifactRecord(
            artifactId: artifactID,
            title: title,
            kind: kind,
            latestVersion: latestVersion,
            latestVersionId: latestVersionID,
            updatedAt: Date(timeIntervalSince1970: updatedAtMs / 1000.0),
            createdAt: Date(timeIntervalSince1970: createdAtMs / 1000.0),
            starred: (dict["starred"] as? Bool) ?? false,
            versionCount: parseInt(dict["versionCount"]),
            pinnedCount: parseInt(dict["pinnedCount"])
        )
    }

    private static func parseArtifactVersionRecord(_ dict: [String: Any]) -> ArtifactVersionRecord? {
        guard let artifactID = nonEmptyString(dict["artifactId"]),
              let version = parseInt(dict["version"]),
              let versionID = nonEmptyString(dict["versionId"]),
              let contentSha256 = dict["contentSha256"] as? String,
              let rawBytes = parseInt(dict["rawBytes"]),
              let pinned = dict["pinned"] as? Bool,
              let change = dict["change"] as? String,
              let createdAtMs = parseDouble(dict["createdAtMs"]) else {
            return nil
        }
        return ArtifactVersionRecord(
            artifactId: artifactID,
            version: version,
            versionId: versionID,
            contentSha256: contentSha256,
            rawBytes: rawBytes,
            pinned: pinned,
            change: change,
            createdAt: Date(timeIntervalSince1970: createdAtMs / 1000.0)
        )
    }

    private static func nonEmptyString(_ raw: Any?) -> String? {
        guard let text = raw as? String else { return nil }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func parseInt(_ raw: Any?) -> Int? {
        if let value = raw as? Int { return value }
        if let value = raw as? UInt64 { return Int(exactly: value) }
        if let num = raw as? NSNumber {
            guard CFGetTypeID(num) != CFBooleanGetTypeID() else { return nil }
            return num.intValue
        }
        return nil
    }

    private static func parseDouble(_ raw: Any?) -> Double? {
        if let value = raw as? Double { return value }
        if let value = raw as? Int { return Double(value) }
        if let value = raw as? UInt64 { return Double(value) }
        if let num = raw as? NSNumber {
            guard CFGetTypeID(num) != CFBooleanGetTypeID() else { return nil }
            return num.doubleValue
        }
        return nil
    }
}

extension CutoverGatedGoatCoreClient {
    public func createArtifact(
        machineID: String,
        title: String,
        kind: String,
        text: String,
        projectID: String?,
        threadID: String?
    ) async throws -> ArtifactWrite {
        try await gated("creating artifact") { underlying in
            guard let artifacts = underlying as? any GoatArtifactsClientProtocol else {
                throw ArtifactsClientError.unavailable
            }
            return try await artifacts.createArtifact(
                machineID: machineID,
                title: title,
                kind: kind,
                text: text,
                projectID: projectID,
                threadID: threadID
            )
        }
    }

    public func updateArtifact(
        machineID: String,
        artifactID: String,
        expectedVersion: Int,
        text: String
    ) async throws -> ArtifactWrite {
        try await gated("updating artifact") { underlying in
            guard let artifacts = underlying as? any GoatArtifactsClientProtocol else {
                throw ArtifactsClientError.unavailable
            }
            return try await artifacts.updateArtifact(
                machineID: machineID,
                artifactID: artifactID,
                expectedVersion: expectedVersion,
                text: text
            )
        }
    }

    public func promoteArtifact(
        machineID: String,
        threadID: String,
        path: String,
        title: String?,
        kind: String?
    ) async throws -> ArtifactWrite {
        try await gated("promoting artifact") { underlying in
            guard let artifacts = underlying as? any GoatArtifactsClientProtocol else {
                throw ArtifactsClientError.unavailable
            }
            return try await artifacts.promoteArtifact(
                machineID: machineID,
                threadID: threadID,
                path: path,
                title: title,
                kind: kind
            )
        }
    }

    public func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
        (underlying as? any GoatArtifactsClientProtocol)?.subscribeArtifactChanges(machineID: machineID)
            ?? AsyncStream { $0.finish() }
    }

    public func artifactCacheEpoch(machineID: String) -> UInt64 {
        (underlying as? any GoatArtifactsClientProtocol)?.artifactCacheEpoch(machineID: machineID) ?? 0
    }
}

extension DeferredLiveGoatCoreClient {
    func createArtifact(
        machineID: String,
        title: String,
        kind: String,
        text: String,
        projectID: String?,
        threadID: String?
    ) async throws -> ArtifactWrite {
        guard let artifacts = resolveForPenPairing() as? any GoatArtifactsClientProtocol else {
            throw ArtifactsClientError.unavailable
        }
        return try await artifacts.createArtifact(
            machineID: machineID,
            title: title,
            kind: kind,
            text: text,
            projectID: projectID,
            threadID: threadID
        )
    }

    func updateArtifact(
        machineID: String,
        artifactID: String,
        expectedVersion: Int,
        text: String
    ) async throws -> ArtifactWrite {
        guard let artifacts = resolveForPenPairing() as? any GoatArtifactsClientProtocol else {
            throw ArtifactsClientError.unavailable
        }
        return try await artifacts.updateArtifact(
            machineID: machineID,
            artifactID: artifactID,
            expectedVersion: expectedVersion,
            text: text
        )
    }

    func promoteArtifact(
        machineID: String,
        threadID: String,
        path: String,
        title: String?,
        kind: String?
    ) async throws -> ArtifactWrite {
        guard let artifacts = resolveForPenPairing() as? any GoatArtifactsClientProtocol else {
            throw ArtifactsClientError.unavailable
        }
        return try await artifacts.promoteArtifact(
            machineID: machineID,
            threadID: threadID,
            path: path,
            title: title,
            kind: kind
        )
    }

    func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
        (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.subscribeArtifactChanges(machineID: machineID)
            ?? AsyncStream { $0.finish() }
    }

    func artifactCacheEpoch(machineID: String) -> UInt64 {
        (resolveForPenPairing() as? any GoatArtifactsClientProtocol)?.artifactCacheEpoch(machineID: machineID) ?? 0
    }
}
