import Foundation

/// Live `GoatArtifactsClientProtocol` implementation for `LiveGoatCoreClient`, backed by canonical
/// `goat2-contracts` artifact RPCs (`artifact_list`, `artifact_get`, `artifact_read_text`,
/// `artifact_set_pinned`, `artifact_rename`, `artifact_set_starred`, `artifact_delete`,
/// `artifact_restore`), matching RN `apps/mobile/src/features/artifacts/artifactsClient.ts`.
extension LiveGoatCoreClient: GoatArtifactsClientProtocol {
    private static let artifactListPageLimit = 100
    private static let artifactListMaxPages = 20

    public func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
        let target = try resolveArtifactTransport(for: machineID)
        var records: [ArtifactRecord] = []
        var cursor: String? = nil
        var seenCursors = Set<String>()

        for _ in 0..<Self.artifactListMaxPages {
            var params: [String: Any] = ["limit": Self.artifactListPageLimit]
            if let cursor {
                params["cursor"] = cursor
            }
            if let remote = target.remoteMachine {
                params["machine"] = remote.wireObject
            }
            let root = try await performArtifactRPC(
                transportEnvironmentID: target.transportEnvironmentID,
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
        let target = try resolveArtifactTransport(for: machineID)
        var params: [String: Any] = ["artifactId": artifactID]
        if let remote = target.remoteMachine {
            params["machine"] = remote.wireObject
        }
        let root = try await performArtifactRPC(
            transportEnvironmentID: target.transportEnvironmentID,
            method: "artifact_get",
            params: params
        )
        return try Self.parseArtifactDetail(from: root)
    }

    public func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
        let target = try resolveArtifactTransport(for: machineID)
        var params: [String: Any] = [
            "artifactId": artifactID,
            "version": version,
        ]
        if let remote = target.remoteMachine {
            params["machine"] = remote.wireObject
        }
        let root = try await performArtifactRPC(
            transportEnvironmentID: target.transportEnvironmentID,
            method: "artifact_read_text",
            params: params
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
        let target = try resolveArtifactTransport(for: machineID)
        var params: [String: Any] = [
            "artifactId": artifactID,
            "version": version,
            "pinned": pinned,
        ]
        if let remote = target.remoteMachine {
            params["machine"] = remote.wireObject
        }
        let root = try await performArtifactRPC(
            transportEnvironmentID: target.transportEnvironmentID,
            method: "artifact_set_pinned",
            params: params
        )
        return try Self.parseArtifactDetail(from: root)
    }

    public func renameArtifact(
        machineID: String,
        artifactID: String,
        title: String
    ) async throws -> ArtifactDetail {
        let target = try resolveArtifactTransport(for: machineID)
        var params: [String: Any] = [
            "artifactId": artifactID,
            "title": title,
        ]
        if let remote = target.remoteMachine {
            params["machine"] = remote.wireObject
        }
        let root = try await performArtifactRPC(
            transportEnvironmentID: target.transportEnvironmentID,
            method: "artifact_rename",
            params: params
        )
        return try Self.parseArtifactDetail(from: root)
    }

    public func setArtifactStarred(
        machineID: String,
        artifactID: String,
        starred: Bool
    ) async throws -> ArtifactDetail {
        let target = try resolveArtifactTransport(for: machineID)
        var params: [String: Any] = [
            "artifactId": artifactID,
            "starred": starred,
        ]
        if let remote = target.remoteMachine {
            params["machine"] = remote.wireObject
        }
        let root = try await performArtifactRPC(
            transportEnvironmentID: target.transportEnvironmentID,
            method: "artifact_set_starred",
            params: params
        )
        return try Self.parseArtifactDetail(from: root)
    }

    public func deleteArtifact(
        machineID: String,
        artifactID: String,
        expectedVersion: Int
    ) async throws {
        let target = try resolveArtifactTransport(for: machineID)
        var params: [String: Any] = [
            "artifactId": artifactID,
            "expectedVersion": expectedVersion,
        ]
        if let remote = target.remoteMachine {
            params["machine"] = remote.wireObject
        }
        let root = try await performArtifactRPC(
            transportEnvironmentID: target.transportEnvironmentID,
            method: "artifact_delete",
            params: params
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
        let target = try resolveArtifactTransport(for: machineID)
        var params: [String: Any] = [
            "artifactId": artifactID,
            "version": version,
            "expectedVersion": expectedVersion,
        ]
        if let remote = target.remoteMachine {
            params["machine"] = remote.wireObject
        }
        let root = try await performArtifactRPC(
            transportEnvironmentID: target.transportEnvironmentID,
            method: "artifact_restore",
            params: params
        )
        guard let writeObj = root["artifactWrite"] as? [String: Any],
              let artifactRaw = writeObj["artifact"] as? [String: Any],
              let versionRaw = writeObj["version"] as? [String: Any],
              let artifact = Self.parseArtifactRecord(artifactRaw),
              let versionRecord = Self.parseArtifactVersionRecord(versionRaw) else {
            throw ArtifactsClientError.badAnswer
        }
        return ArtifactWrite(artifact: artifact, version: versionRecord)
    }

    // MARK: - Transport & Wire Decoders

    private func resolveArtifactTransport(
        for machineID: String
    ) throws -> (transportEnvironmentID: String, remoteMachine: RemoteMachineWireTarget?) {
        let trimmed = machineID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw ArtifactsClientError.notConnected
        }
        let (transportEnvID, remote): (String, RemoteMachineWireTarget?)
        if lock.withLock({ pairedMachines[trimmed] != nil }) {
            transportEnvID = trimmed
            remote = nil
        } else if let peer = frames.catalog.fleetPeer(nodeID: trimmed) {
            transportEnvID = peer.transportEnvironmentID
            remote = RemoteMachineWireTarget(nodeID: peer.nodeID, name: peer.label)
        } else {
            throw ArtifactsClientError.notConnected
        }
        let isConnected = lock.withLock {
            socketIDByEnv[transportEnvID] != nil && !revokedEnvIDs.contains(transportEnvID)
        }
        guard isConnected else {
            throw ArtifactsClientError.notConnected
        }
        return (transportEnvID, remote)
    }

    private func performArtifactRPC(
        transportEnvironmentID: String,
        method: String,
        params: [String: Any]
    ) async throws -> [String: Any] {
        let raw: String?
        do {
            raw = try await performCanonicalRPC(
                environmentID: transportEnvironmentID,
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
