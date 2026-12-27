import CryptoKit
import Foundation

// MARK: - 7-Day Deleted Thread Receipts (`U-P0-4` / `U-P0-12`) & U-P1-6 Response Records

public struct ThreadDeleteReceiptRecord: Identifiable, Sendable, Equatable {
    public var id: String { "\(environmentID)::\(receiptID)" }
    public let environmentID, receiptID, threadID, deletedAt, expiresAt: String
    public let title, projectID, branch, restoredAt: String?
    public init(environmentID: String, receiptID: String, threadID: String, title: String? = nil, projectID: String? = nil, branch: String? = nil, deletedAt: String, expiresAt: String, restoredAt: String? = nil) {
        self.environmentID = environmentID; self.receiptID = receiptID; self.threadID = threadID
        self.title = title; self.projectID = projectID; self.branch = branch
        self.deletedAt = deletedAt; self.expiresAt = expiresAt; self.restoredAt = restoredAt
    }
}

public struct DevImportReportRecord: Sendable, Equatable {
    public let settingsStatus, providerInstancesStatus, projectsStatus, approvedSetupScriptsStatus: String
    public let providerInstancesImported, projectsImported, projectsSkipped, approvedSetupScriptsImported: Int
}

public struct ArtifactRenderRecord: Sendable, Equatable {
    public let renderURL, artifactID, versionID, contentSHA256: String
    public let expiresAtMs, frameGeneration: UInt64
    public let version: UInt32
    public let storageGranted: Bool
    public let bridgeHandle: String?
}

public struct BotApiStatusRecord: Sendable, Equatable {
    public let botID, path: String
    public let enabled, actsAsOwner: Bool
    public let keyID, keyHint, issuedAt: String?
    public let keyGeneration, permissionVersion: UInt64
}

public struct BotApiAttemptRecord: Identifiable, Sendable, Equatable {
    public var id: String { "\(at)::\(firstAt)::\(code)::\(status)" }
    public let at, firstAt, code: String
    public let status, count: Int
    public let asOwner: Bool
    public let threadID, preview, reason: String?
}

public struct DesktopAppEntryRecord: Identifiable, Sendable, Equatable {
    public let id, name: String
    public let bundleID, path: String?
    public let running, frontmost, installed, alwaysAllowed: Bool
}

public struct DesktopAppsListingRecord: Sendable, Equatable {
    public let platform: String
    public let computerUseEnabled, windowTitlesAvailable: Bool
    public let unavailableReason: String?
    public let apps: [DesktopAppEntryRecord]
}

public struct OpenedProjectFolderRecord: Sendable, Equatable {
    public let projectID, title, workspaceRoot: String
    public let created: Bool
}

public struct SurfaceIconURLRecord: Sendable, Equatable {
    public let relativeURL: String
    public let expiresAtMs: UInt64?

    public init(relativeURL: String, expiresAtMs: UInt64? = nil) {
        self.relativeURL = relativeURL
        self.expiresAtMs = expiresAtMs
    }
}

// MARK: - Protocol Seam

public protocol GoatGroupsAttentionAndExtendedRpcsProtocol: Sendable {
    func listDeleteReceipts(environmentID: String?) async throws -> [ThreadDeleteReceiptRecord]
    func restoreDeletedThread(environmentID: String?, receiptID: String) async throws -> String?
    func purgeDeleteReceipt(environmentID: String?, receiptID: String) async throws -> String

    func subscribeThreadGroups(environmentID: String?) -> AsyncStream<ThreadGroupsSubscriptionEvent>
    func subscribeAttention(environmentID: String?, afterSequence: UInt64?) -> AsyncStream<ThreadAttentionSubscriptionEvent>
    func createThreadGroup(environmentID: String?, title: String?, projectID: String?, members: [ThreadGroupMemberInputRecord], rollbackOnEmpty: Bool?) async throws -> ThreadGroupRecord
    func updateThreadGroup(environmentID: String?, groupID: String, expectedRevision: UInt64?, title: String?, addMembers: [ThreadGroupMemberInputRecord], removeMembers: [ThreadGroupMemberRefRecord], position: UInt32?, rollbackOnEmpty: Bool?) async throws -> ThreadGroupRecord
    func deleteThreadGroup(environmentID: String?, groupID: String, expectedRevision: UInt64?) async throws -> ThreadGroupDeleteOutcome
    func forceStopThread(environmentID: String?, threadID: String, host: String?, runID: String?, reason: String?) async throws -> ThreadForceStopOutcome

    func importFromDev(environmentID: String?) async throws -> DevImportReportRecord
    func openArtifactRender(environmentID: String?, artifactID: String, version: UInt32?, shellKind: String, origin: String?, storageCapability: Bool, machineNodeID: String?, machineName: String?) async throws -> ArtifactRenderRecord
    func queryBotApiStatus(environmentID: String?, botID: String) async throws -> BotApiStatusRecord
    func listBotApiAttempts(environmentID: String?, botID: String) async throws -> [BotApiAttemptRecord]
    func listDesktopApps(environmentID: String?, threadID: String?) async throws -> DesktopAppsListingRecord
    func openProjectFolder(environmentID: String?, workspaceRoot: String) async throws -> OpenedProjectFolderRecord
    func mintSurfaceIconURL(environmentID: String?, iconHash: String) async throws -> SurfaceIconURLRecord
    /// The PNG behind `iconHash`: mints its URL, downloads it over Pen and checks it against the hash.
    func loadSurfaceIcon(environmentID: String?, iconHash: String) async throws -> Data
}

// MARK: - LiveGoatCoreClient Implementation

extension LiveGoatCoreClient: GoatGroupsAttentionAndExtendedRpcsProtocol {
    // MARK: Delete Receipts (`U-P0-4` / `U-P0-12`)

    public func listDeleteReceipts(environmentID: String?) async throws -> [ThreadDeleteReceiptRecord] {
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "list_delete_receipts", paramsJSON: "{}", clientRequestID: UUID().uuidString
        )
        let payload = Self.rpcPayload(raw)
        let list = (payload["deleteReceipts"] as? [[String: Any]]) ?? []
        return list.compactMap { Self.parseDeleteReceipt($0, environmentID: envID) }
    }

    public func restoreDeletedThread(environmentID: String?, receiptID: String) async throws -> String? {
        guard let cleanReceipt = receiptID.rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Delete receipt identifier is required.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "restore_deleted_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["receiptId": cleanReceipt]),
            clientRequestID: UUID().uuidString
        )
        let threadID = (Self.rpcPayload(raw)["threadId"] as? String)?.rpcTrimmedNonEmpty
        notifyWorkspaceChangedCoalesced(urgent: true)
        return threadID
    }

    public func purgeDeleteReceipt(environmentID: String?, receiptID: String) async throws -> String {
        guard let cleanReceipt = receiptID.rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Delete receipt identifier is required.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "purge_delete_receipt",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["receiptId": cleanReceipt]),
            clientRequestID: UUID().uuidString
        )
        return (Self.rpcPayload(raw)["purgedDeleteReceiptId"] as? String)?.rpcTrimmedNonEmpty ?? cleanReceipt
    }

    // MARK: Thread Groups & Live Attention (`U-P0-13`)

    public func subscribeThreadGroups(environmentID: String?) -> AsyncStream<ThreadGroupsSubscriptionEvent> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty) else {
            return AsyncStream { $0.finish() }
        }
        return openLiveSubscriptionStream(
            environmentID: envID, subscribeType: "subscribe_thread_groups",
            subIDPrefix: "sub-thread-groups", acceptedFrameTypes: ["thread_groups", "error"]
        ) { env, subID, frameType, root, _ in
            if frameType == "error" {
                let code = (root["code"] as? String) ?? "error"
                return .refused(environmentID: env, subID: subID, code: code, message: (root["message"] as? String) ?? code)
            }
            let groups = ((root["groups"] as? [[String: Any]]) ?? []).compactMap { Self.parseThreadGroup($0, environmentID: env) }
            return .snapshot(
                environmentID: env, subID: subID, groups: groups,
                cursor: (root["cursor"] as? String)?.rpcTrimmedNonEmpty,
                nextCursor: (root["nextCursor"] as? String)?.rpcTrimmedNonEmpty,
                hasMore: (root["hasMore"] as? Bool) ?? false
            )
        }
    }

    public func subscribeAttention(environmentID: String?, afterSequence: UInt64?) -> AsyncStream<ThreadAttentionSubscriptionEvent> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty) else {
            return AsyncStream { $0.finish() }
        }
        var extra: [String: Any] = [:]
        if let afterSequence { extra["afterSequence"] = afterSequence }
        return openLiveSubscriptionStream(
            environmentID: envID, subscribeType: "subscribe_attention",
            subIDPrefix: "sub-attention", extraFields: extra, acceptedFrameTypes: ["attention", "error"]
        ) { env, subID, frameType, root, _ in
            if frameType == "error" {
                let code = (root["code"] as? String) ?? "error"
                return .refused(environmentID: env, subID: subID, code: code, message: (root["message"] as? String) ?? code)
            }
            let rawEvents = (root["events"] as? [[String: Any]]) ?? []
            let events = rawEvents.compactMap { Self.parseAttentionEvent($0, environmentID: env) }
            let gap: ThreadAttentionGapRecord? = (root["gap"] as? [String: Any]).flatMap { g in
                guard let from = LiveGoatCoreClientProjections.uint64Value(g["from"]),
                      let to = LiveGoatCoreClientProjections.uint64Value(g["to"]) else { return nil }
                return ThreadAttentionGapRecord(from: from, to: to)
            }
            return .batch(environmentID: env, subID: subID, events: events, gap: gap, caughtUp: rawEvents.count < ThreadAttentionCursorReducer.attentionPageSize)
        }
    }

    public func createThreadGroup(
        environmentID: String?, title: String?, projectID: String? = nil,
        members: [ThreadGroupMemberInputRecord] = [], rollbackOnEmpty: Bool? = false
    ) async throws -> ThreadGroupRecord {
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        var input: [String: Any] = [:]
        if let t = title?.rpcTrimmedNonEmpty { input["title"] = t }
        if let p = projectID?.rpcTrimmedNonEmpty { input["projectId"] = p }
        if !members.isEmpty { input["members"] = members.map { $0.toWireObject() } }
        if let rollbackOnEmpty { input["rollbackOnEmpty"] = rollbackOnEmpty }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "orchestration_change",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": ["op": "create_group", "input": input]]),
            clientRequestID: UUID().uuidString
        )
        guard let groupObj = Self.rpcPayload(raw)["threadGroup"] as? [String: Any],
              let parsed = Self.parseThreadGroup(groupObj, environmentID: envID) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return the created thread group.")
        }
        return parsed
    }

    public func updateThreadGroup(
        environmentID: String?, groupID: String, expectedRevision: UInt64? = nil, title: String? = nil,
        addMembers: [ThreadGroupMemberInputRecord] = [], removeMembers: [ThreadGroupMemberRefRecord] = [],
        position: UInt32? = nil, rollbackOnEmpty: Bool? = nil
    ) async throws -> ThreadGroupRecord {
        guard let cleanGroupID = groupID.rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread group identifier is required.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        var input: [String: Any] = ["groupId": cleanGroupID]
        if let expectedRevision { input["expectedRevision"] = expectedRevision }
        if let title { input["title"] = title.trimmingCharacters(in: .whitespacesAndNewlines) }
        if !addMembers.isEmpty { input["addMembers"] = addMembers.map { $0.toWireObject() } }
        if !removeMembers.isEmpty { input["removeMembers"] = removeMembers.map { $0.toWireObject() } }
        if let position { input["position"] = position }
        if let rollbackOnEmpty { input["rollbackOnEmpty"] = rollbackOnEmpty }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "orchestration_change",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": ["op": "update_group", "input": input]]),
            clientRequestID: UUID().uuidString
        )
        guard let groupObj = Self.rpcPayload(raw)["threadGroup"] as? [String: Any],
              let parsed = Self.parseThreadGroup(groupObj, environmentID: envID) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return the updated thread group.")
        }
        return parsed
    }

    public func deleteThreadGroup(environmentID: String?, groupID: String, expectedRevision: UInt64? = nil) async throws -> ThreadGroupDeleteOutcome {
        guard let cleanGroupID = groupID.rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread group identifier is required.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        var input: [String: Any] = ["groupId": cleanGroupID]
        if let expectedRevision { input["expectedRevision"] = expectedRevision }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "orchestration_change",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": ["op": "delete_group", "input": input]]),
            clientRequestID: UUID().uuidString
        )
        let deletedObj = Self.rpcPayload(raw)["threadGroupDeleted"] as? [String: Any]
        return ThreadGroupDeleteOutcome(
            groupID: (deletedObj?["groupId"] as? String)?.rpcTrimmedNonEmpty ?? cleanGroupID,
            deleted: (deletedObj?["deleted"] as? Bool) ?? true
        )
    }

    public func forceStopThread(environmentID: String?, threadID: String, host: String? = nil, runID: String? = nil, reason: String? = nil) async throws -> ThreadForceStopOutcome {
        let scoped = HostScopedThreadID.parse(threadID)
        guard let rawThreadID = (scoped?.threadID ?? threadID).rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread identifier is required.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty ?? scoped?.environmentID)
        var input: [String: Any] = ["threadId": rawThreadID]
        if let host = host?.rpcTrimmedNonEmpty { input["host"] = host }
        if let runID = runID?.rpcTrimmedNonEmpty { input["runId"] = runID }
        if let reason = reason?.rpcTrimmedNonEmpty { input["reason"] = String(reason.prefix(500)) }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "orchestration_change",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": ["op": "force_stop", "input": input]]),
            clientRequestID: UUID().uuidString
        )
        let fs = Self.rpcPayload(raw)["forceStop"] as? [String: Any]
        return ThreadForceStopOutcome(
            threadID: rawThreadID,
            status: (fs?["status"] as? String)?.rpcTrimmedNonEmpty ?? "stopped",
            auditID: ((fs?["audit"] as? [String: Any])?["auditId"] as? String)?.rpcTrimmedNonEmpty
        )
    }

    // MARK: U-P1-6 Remaining 6 Phone-Allowed RPCs

    public func importFromDev(environmentID: String?) async throws -> DevImportReportRecord {
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "import_from_dev", paramsJSON: "{}", clientRequestID: UUID().uuidString
        )
        let payload = Self.rpcPayload(raw)
        let report = (payload["devImport"] as? [String: Any]) ?? payload
        return DevImportReportRecord(
            settingsStatus: (report["settings"] as? String) ?? "skipped",
            providerInstancesStatus: (report["providerInstances"] as? String) ?? "skipped",
            projectsStatus: (report["projects"] as? String) ?? "skipped",
            approvedSetupScriptsStatus: (report["approvedSetupScripts"] as? String) ?? "skipped",
            providerInstancesImported: Self.intValue(report["providerInstancesImported"]),
            projectsImported: Self.intValue(report["projectsImported"]),
            projectsSkipped: Self.intValue(report["projectsSkipped"]),
            approvedSetupScriptsImported: Self.intValue(report["approvedSetupScriptsImported"])
        )
    }

    public func openArtifactRender(
        environmentID: String?, artifactID: String, version: UInt32? = nil, shellKind: String = "mobile",
        origin: String? = nil, storageCapability: Bool = false, machineNodeID: String? = nil, machineName: String? = nil
    ) async throws -> ArtifactRenderRecord {
        guard let cleanArtifact = artifactID.rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Artifact identifier is required.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        var shellObj: [String: Any] = ["kind": shellKind]
        if let origin = origin?.rpcTrimmedNonEmpty { shellObj["origin"] = origin }
        var params: [String: Any] = ["artifactId": cleanArtifact, "shell": shellObj]
        if let version { params["version"] = version }
        if storageCapability { params["capabilities"] = ["storage": true] }
        if let nodeID = machineNodeID?.rpcTrimmedNonEmpty {
            params["machine"] = ["nodeId": nodeID, "name": machineName?.rpcTrimmedNonEmpty ?? nodeID]
        }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "artifact_render_open",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString
        )
        let payload = Self.rpcPayload(raw)
        let render = (payload["artifactRender"] as? [String: Any]) ?? payload
        guard let renderURL = (render["renderUrl"] as? String)?.rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Host did not return an artifact render URL.")
        }
        return ArtifactRenderRecord(
            renderURL: renderURL,
            artifactID: (render["artifactId"] as? String)?.rpcTrimmedNonEmpty ?? cleanArtifact,
            versionID: (render["versionId"] as? String) ?? "",
            contentSHA256: (render["contentSha256"] as? String) ?? "",
            expiresAtMs: LiveGoatCoreClientProjections.uint64Value(render["expiresAt"]) ?? 0,
            frameGeneration: LiveGoatCoreClientProjections.uint64Value(render["frameGeneration"]) ?? 0,
            version: UInt32(clamping: Self.intValue(render["version"])),
            storageGranted: ((render["capabilities"] as? [String: Any])?["storage"] as? Bool) ?? false,
            bridgeHandle: (render["bridgeHandle"] as? String)?.rpcTrimmedNonEmpty
        )
    }

    public func queryBotApiStatus(environmentID: String?, botID: String) async throws -> BotApiStatusRecord {
        guard let cleanBotID = botID.rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Bot identifier is required.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "bot_api",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": ["op": "status", "botId": cleanBotID]]),
            clientRequestID: UUID().uuidString
        )
        let payload = Self.rpcPayload(raw)
        let botApi = (payload["botApi"] as? [String: Any]) ?? payload
        let status = (botApi["status"] as? [String: Any]) ?? botApi
        return BotApiStatusRecord(
            botID: (status["botId"] as? String)?.rpcTrimmedNonEmpty ?? cleanBotID,
            path: (status["path"] as? String) ?? "/v1/bots/\(cleanBotID)/messages",
            enabled: (status["enabled"] as? Bool) ?? false,
            actsAsOwner: (status["actsAsOwner"] as? Bool) ?? false,
            keyID: (status["keyId"] as? String)?.rpcTrimmedNonEmpty,
            keyHint: (status["keyHint"] as? String)?.rpcTrimmedNonEmpty,
            issuedAt: (status["issuedAt"] as? String)?.rpcTrimmedNonEmpty,
            keyGeneration: LiveGoatCoreClientProjections.uint64Value(status["keyGeneration"]) ?? 0,
            permissionVersion: LiveGoatCoreClientProjections.uint64Value(status["permissionVersion"]) ?? 0
        )
    }

    public func listBotApiAttempts(environmentID: String?, botID: String) async throws -> [BotApiAttemptRecord] {
        guard let cleanBotID = botID.rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Bot identifier is required.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "bot_api",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": ["op": "list_attempts", "botId": cleanBotID]]),
            clientRequestID: UUID().uuidString
        )
        let payload = Self.rpcPayload(raw)
        let botApi = (payload["botApi"] as? [String: Any]) ?? payload
        return ((botApi["attempts"] as? [[String: Any]]) ?? []).compactMap { row in
            guard let at = (row["at"] as? String)?.rpcTrimmedNonEmpty,
                  let code = (row["code"] as? String)?.rpcTrimmedNonEmpty else { return nil }
            return BotApiAttemptRecord(
                at: at, firstAt: (row["firstAt"] as? String)?.rpcTrimmedNonEmpty ?? at, code: code,
                status: Self.intValue(row["status"]), count: max(1, Self.intValue(row["count"])),
                asOwner: (row["asOwner"] as? Bool) ?? false,
                threadID: (row["thread"] as? String)?.rpcTrimmedNonEmpty,
                preview: (row["preview"] as? String)?.rpcTrimmedNonEmpty,
                reason: (row["reason"] as? String)?.rpcTrimmedNonEmpty
            )
        }
    }

    public func listDesktopApps(environmentID: String?, threadID: String? = nil) async throws -> DesktopAppsListingRecord {
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        var params: [String: Any] = [:]
        if let tid = threadID?.rpcTrimmedNonEmpty { params["threadId"] = HostScopedThreadID.rawThreadID(from: tid) }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "list_desktop_apps",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString
        )
        let payload = Self.rpcPayload(raw)
        let listing = (payload["desktopApps"] as? [String: Any]) ?? payload
        let apps: [DesktopAppEntryRecord] = ((listing["apps"] as? [[String: Any]]) ?? []).compactMap { app in
            guard let id = (app["id"] as? String)?.rpcTrimmedNonEmpty, let name = (app["name"] as? String)?.rpcTrimmedNonEmpty else { return nil }
            return DesktopAppEntryRecord(
                id: id, name: name, bundleID: (app["bundleId"] as? String)?.rpcTrimmedNonEmpty,
                path: (app["path"] as? String)?.rpcTrimmedNonEmpty,
                running: (app["running"] as? Bool) ?? false, frontmost: (app["frontmost"] as? Bool) ?? false,
                installed: (app["installed"] as? Bool) ?? false, alwaysAllowed: (app["alwaysAllowed"] as? Bool) ?? false
            )
        }
        return DesktopAppsListingRecord(
            platform: (listing["platform"] as? String) ?? "unknown",
            computerUseEnabled: (listing["computerUseEnabled"] as? Bool) ?? false,
            windowTitlesAvailable: (listing["windowTitlesAvailable"] as? Bool) ?? false,
            unavailableReason: (listing["unavailableReason"] as? String)?.rpcTrimmedNonEmpty,
            apps: apps
        )
    }

    public func openProjectFolder(environmentID: String?, workspaceRoot: String) async throws -> OpenedProjectFolderRecord {
        guard let cleanRoot = workspaceRoot.rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Workspace folder path is required."))
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "open_project_folder",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["workspaceRoot": cleanRoot]), clientRequestID: UUID().uuidString
        )
        let payload = Self.rpcPayload(raw)
        let opened = (payload["projectOpened"] as? [String: Any]) ?? payload
        let project = (opened["project"] as? [String: Any]) ?? [:]
        return OpenedProjectFolderRecord(
            projectID: (project["id"] as? String) ?? "",
            title: (project["title"] as? String) ?? URL(fileURLWithPath: cleanRoot).lastPathComponent,
            workspaceRoot: (project["workspaceRoot"] as? String) ?? cleanRoot,
            created: (opened["created"] as? Bool) ?? false
        )
    }

    public func mintSurfaceIconURL(environmentID: String?, iconHash: String) async throws -> SurfaceIconURLRecord {
        let cleanHash = iconHash.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard cleanHash.count == 64, cleanHash.allSatisfy({ ("0"..."9").contains($0) || ("a"..."f").contains($0) }) else {
            throw GoatCoreError.rpcFailure(message: "Surface icon hash must be a 64-character SHA-256 hex digest.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID, method: "surface_icon_url",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["iconHash": cleanHash]), clientRequestID: UUID().uuidString
        )
        let payload = Self.rpcPayload(raw)
        let asset = (payload["assetUrl"] as? [String: Any]) ?? payload
        guard let relativeURL = (asset["relativeUrl"] as? String)?.rpcTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a surface icon URL.")
        }
        return SurfaceIconURLRecord(
            relativeURL: relativeURL,
            expiresAtMs: LiveGoatCoreClientProjections.uint64Value(asset["expiresAt"])
        )
    }

    // MARK: Private Helpers

    /// `MAX_SURFACE_ICON_BYTES` (`crates/goat2-host-assets/src/assets/surface_icons.rs:27`).
    static let maxSurfaceIconBytes: UInt64 = 65_536

    public func loadSurfaceIcon(environmentID: String?, iconHash: String) async throws -> Data {
        let envID = try resolveEnvironmentID(explicit: environmentID?.rpcTrimmedNonEmpty)
        let minted = try await mintSurfaceIconURL(environmentID: envID, iconHash: iconHash)
        guard Self.isSentAttachmentAssetPath(minted.relativeURL) else {
            throw GoatCoreError.rpcFailure(message: "Host returned an invalid surface icon URL.")
        }
        let request = try makePenHttpRequest(environmentID: envID, method: "GET", path: minted.relativeURL, timeoutMs: 15_000)
        let response = try await bridge.penHttpFetchData(request: request, maxBytes: Self.maxSurfaceIconBytes)
        guard (200..<300).contains(response.status), !response.data.isEmpty,
              UInt64(response.data.count) <= Self.maxSurfaceIconBytes else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Could not download the surface icon."))
        }
        let digest = SHA256.hash(data: response.data).map { String(format: "%02x", $0) }.joined()
        guard digest == WorkLogSurfaceIconLoader.cleanHash(iconHash) else {
            throw GoatCoreError.rpcFailure(message: "The surface icon does not match its hash.")
        }
        return response.data
    }

    private static func rpcPayload(_ raw: String?) -> [String: Any] {
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return (root["value"] as? [String: Any]) ?? root
    }

    private static func parseDeleteReceipt(_ obj: [String: Any], environmentID: String) -> ThreadDeleteReceiptRecord? {
        guard let receiptID = (obj["receiptId"] as? String)?.rpcTrimmedNonEmpty,
              let threadID = (obj["threadId"] as? String)?.rpcTrimmedNonEmpty,
              let deletedAt = (obj["deletedAt"] as? String)?.rpcTrimmedNonEmpty,
              let expiresAt = (obj["expiresAt"] as? String)?.rpcTrimmedNonEmpty else { return nil }
        return ThreadDeleteReceiptRecord(
            environmentID: environmentID, receiptID: receiptID, threadID: threadID,
            title: (obj["title"] as? String)?.rpcTrimmedNonEmpty, projectID: (obj["projectId"] as? String)?.rpcTrimmedNonEmpty,
            branch: (obj["branch"] as? String)?.rpcTrimmedNonEmpty, deletedAt: deletedAt, expiresAt: expiresAt,
            restoredAt: (obj["restoredAt"] as? String)?.rpcTrimmedNonEmpty
        )
    }

    private static func parseThreadGroup(_ obj: [String: Any], environmentID: String) -> ThreadGroupRecord? {
        guard let groupID = (obj["groupId"] as? String)?.rpcTrimmedNonEmpty else { return nil }
        let ownerMachine = (obj["ownerMachine"] as? String)?.rpcTrimmedNonEmpty ?? environmentID
        let members: [ThreadGroupMemberRecord] = ((obj["members"] as? [[String: Any]]) ?? []).compactMap { m in
            guard let tid = (m["threadId"] as? String)?.rpcTrimmedNonEmpty else { return nil }
            let mid = (m["machineId"] as? String)?.rpcTrimmedNonEmpty ?? ownerMachine
            let rawRole = (m["role"] as? String)?.rpcTrimmedNonEmpty ?? "member"
            return ThreadGroupMemberRecord(machineID: mid, threadID: tid, role: ThreadGroupMemberRole(wireValue: rawRole), rawRole: rawRole)
        }
        return ThreadGroupRecord(
            groupID: groupID, environmentID: environmentID, title: (obj["title"] as? String)?.rpcTrimmedNonEmpty,
            ownerMachine: ownerMachine, projectID: (obj["projectId"] as? String)?.rpcTrimmedNonEmpty,
            members: members, createdBy: (obj["createdBy"] as? String) ?? "person",
            rollbackOnEmpty: (obj["rollbackOnEmpty"] as? Bool) ?? false,
            position: UInt32(clamping: intValue(obj["position"])),
            revision: LiveGoatCoreClientProjections.uint64Value(obj["revision"]) ?? 0,
            createdAt: (obj["createdAt"] as? String) ?? "", updatedAt: (obj["updatedAt"] as? String) ?? ""
        )
    }

    private static func parseAttentionEvent(_ obj: [String: Any], environmentID: String) -> ThreadAttentionEventRecord? {
        guard let eventID = (obj["eventId"] as? String)?.rpcTrimmedNonEmpty,
              let threadID = (obj["threadId"] as? String)?.rpcTrimmedNonEmpty,
              let seq = LiveGoatCoreClientProjections.uint64Value(obj["sequence"]) else { return nil }
        let req = obj["request"] as? [String: Any]
        let gen = (obj["generation"] as? Int64) ?? (obj["generation"] as? Int).map(Int64.init) ?? (obj["generation"] as? NSNumber)?.int64Value ?? 0
        return ThreadAttentionEventRecord(
            environmentID: environmentID, botID: (obj["botId"] as? String) ?? "",
            botName: (obj["botName"] as? String) ?? "GOAT", threadID: threadID,
            requestID: (obj["requestId"] as? String)?.rpcTrimmedNonEmpty ?? (req?["requestId"] as? String)?.rpcTrimmedNonEmpty,
            requestKind: (req?["kind"] as? String)?.rpcTrimmedNonEmpty,
            eventID: eventID, sequence: seq, kind: ThreadAttentionKind(wireValue: (obj["kind"] as? String) ?? ""),
            generation: gen, occurredAt: (obj["occurredAt"] as? String) ?? ""
        )
    }

    private static func intValue(_ v: Any?) -> Int {
        (v as? Int) ?? (v as? UInt64).map(Int.init(clamping:)) ?? (v as? NSNumber)?.intValue ?? 0
    }
}

// MARK: - Forwarding Through CutoverGatedGoatCoreClient & DeferredLiveGoatCoreClient

protocol MobileGroupsAttentionForwarding: GoatCoreClientProtocol, GoatGroupsAttentionAndExtendedRpcsProtocol {}
extension CutoverGatedGoatCoreClient: MobileGroupsAttentionForwarding {}
extension DeferredLiveGoatCoreClient: MobileGroupsAttentionForwarding {}

extension MobileGroupsAttentionForwarding {
    private func liveTarget() async throws -> LiveGoatCoreClient { try await mobileLiveClient(self) }

    public func listDeleteReceipts(environmentID: String?) async throws -> [ThreadDeleteReceiptRecord] { try await liveTarget().listDeleteReceipts(environmentID: environmentID) }
    public func restoreDeletedThread(environmentID: String?, receiptID: String) async throws -> String? { try await liveTarget().restoreDeletedThread(environmentID: environmentID, receiptID: receiptID) }
    public func purgeDeleteReceipt(environmentID: String?, receiptID: String) async throws -> String { try await liveTarget().purgeDeleteReceipt(environmentID: environmentID, receiptID: receiptID) }
    public func subscribeThreadGroups(environmentID: String?) -> AsyncStream<ThreadGroupsSubscriptionEvent> {
        AsyncStream { continuation in
            let task = Task {
                guard let live = try? await mobileLiveClient(self) else {
                    continuation.finish()
                    return
                }
                for await event in live.subscribeThreadGroups(environmentID: environmentID) {
                    if Task.isCancelled { break }
                    continuation.yield(event)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
    public func subscribeAttention(environmentID: String?, afterSequence: UInt64?) -> AsyncStream<ThreadAttentionSubscriptionEvent> {
        AsyncStream { continuation in
            let task = Task {
                guard let live = try? await mobileLiveClient(self) else {
                    continuation.finish()
                    return
                }
                for await event in live.subscribeAttention(environmentID: environmentID, afterSequence: afterSequence) {
                    if Task.isCancelled { break }
                    continuation.yield(event)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
    public func createThreadGroup(environmentID: String?, title: String?, projectID: String?, members: [ThreadGroupMemberInputRecord], rollbackOnEmpty: Bool?) async throws -> ThreadGroupRecord {
        try await liveTarget().createThreadGroup(environmentID: environmentID, title: title, projectID: projectID, members: members, rollbackOnEmpty: rollbackOnEmpty)
    }
    public func updateThreadGroup(environmentID: String?, groupID: String, expectedRevision: UInt64?, title: String?, addMembers: [ThreadGroupMemberInputRecord], removeMembers: [ThreadGroupMemberRefRecord], position: UInt32?, rollbackOnEmpty: Bool?) async throws -> ThreadGroupRecord {
        try await liveTarget().updateThreadGroup(environmentID: environmentID, groupID: groupID, expectedRevision: expectedRevision, title: title, addMembers: addMembers, removeMembers: removeMembers, position: position, rollbackOnEmpty: rollbackOnEmpty)
    }
    public func deleteThreadGroup(environmentID: String?, groupID: String, expectedRevision: UInt64?) async throws -> ThreadGroupDeleteOutcome { try await liveTarget().deleteThreadGroup(environmentID: environmentID, groupID: groupID, expectedRevision: expectedRevision) }
    public func forceStopThread(environmentID: String?, threadID: String, host: String?, runID: String?, reason: String?) async throws -> ThreadForceStopOutcome { try await liveTarget().forceStopThread(environmentID: environmentID, threadID: threadID, host: host, runID: runID, reason: reason) }
    public func importFromDev(environmentID: String?) async throws -> DevImportReportRecord { try await liveTarget().importFromDev(environmentID: environmentID) }
    public func openArtifactRender(environmentID: String?, artifactID: String, version: UInt32?, shellKind: String, origin: String?, storageCapability: Bool, machineNodeID: String?, machineName: String?) async throws -> ArtifactRenderRecord {
        try await liveTarget().openArtifactRender(environmentID: environmentID, artifactID: artifactID, version: version, shellKind: shellKind, origin: origin, storageCapability: storageCapability, machineNodeID: machineNodeID, machineName: machineName)
    }
    public func queryBotApiStatus(environmentID: String?, botID: String) async throws -> BotApiStatusRecord { try await liveTarget().queryBotApiStatus(environmentID: environmentID, botID: botID) }
    public func listBotApiAttempts(environmentID: String?, botID: String) async throws -> [BotApiAttemptRecord] { try await liveTarget().listBotApiAttempts(environmentID: environmentID, botID: botID) }
    public func listDesktopApps(environmentID: String?, threadID: String?) async throws -> DesktopAppsListingRecord { try await liveTarget().listDesktopApps(environmentID: environmentID, threadID: threadID) }
    public func openProjectFolder(environmentID: String?, workspaceRoot: String) async throws -> OpenedProjectFolderRecord { try await liveTarget().openProjectFolder(environmentID: environmentID, workspaceRoot: workspaceRoot) }
    public func mintSurfaceIconURL(environmentID: String?, iconHash: String) async throws -> SurfaceIconURLRecord { try await liveTarget().mintSurfaceIconURL(environmentID: environmentID, iconHash: iconHash) }
    public func loadSurfaceIcon(environmentID: String?, iconHash: String) async throws -> Data { try await liveTarget().loadSurfaceIcon(environmentID: environmentID, iconHash: iconHash) }
}

private extension String {
    var rpcTrimmedNonEmpty: String? {
        let t = trimmingCharacters(in: .whitespacesAndNewlines)
        return t.isEmpty ? nil : t
    }
}
