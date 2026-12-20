import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Thin Swift bridge over Rust `BotSessionStoreHandle`
/// (`crates/goat2-client-ffi/src/domains_parity_ffi/bot_session.rs`).
/// Routes cold-start roster hydration (`IMG_3526`), host frame ingestion, chat-tab/routine/approval
/// projection, and closed-schema `ClientFrame` building through Rust when `GoatClientCore` is linked.
public final class RustBotSessionStoreBridge: @unchecked Sendable {
    #if canImport(GoatClientCore)
    private let handle = GoatClientCore.BotSessionStoreHandle()
    #else
    private struct EnvFallbackState {
        var isOnline = false
        var botsSnapshotReady = false
        var cachedBots: [BotRosterItem] = []
        var liveBotIDs: Set<String> = []
    }
    private let lock = NSLock()
    private var envStates: [String: EnvFallbackState] = [:]
    #endif

    public init() {}

    public var schemaVersion: Int32 {
        #if canImport(GoatClientCore)
        return handle.schemaVersion()
        #else
        return 1
        #endif
    }

    public func setHostState(
        environmentID: String,
        machineLabel: String,
        isOnline: Bool,
        authExpired: Bool = false,
        canOperate: Bool = true,
        canManageRoutines: Bool = false,
        isRemoteHub: Bool = false,
        poolOwnerNodeID: String? = nil
    ) {
        #if canImport(GoatClientCore)
        var payload: [String: Any] = [
            "schemaVersion": 1,
            "environmentId": environmentID,
            "machineLabel": machineLabel,
            "isOnline": isOnline,
            "authExpired": authExpired,
            "canOperate": canOperate,
            "canManageRoutines": canManageRoutines,
            "isRemoteHub": isRemoteHub,
        ]
        if let poolOwnerNodeID { payload["poolOwnerNodeId"] = poolOwnerNodeID }
        _ = try? handle.setHostStateJson(payloadJson: LiveGoatCoreClientProjections.encodeJSON(payload))
        #else
        lock.withLock {
            var st = envStates[environmentID] ?? EnvFallbackState()
            st.isOnline = isOnline
            if !isOnline { st.botsSnapshotReady = false }
            envStates[environmentID] = st
        }
        #endif
    }

    @discardableResult
    public func hydrateHotShellBots(scopeKey: String, bots: [BotRosterItem], nowMs: Int64) -> Int {
        #if canImport(GoatClientCore)
        let wireBots: [[String: Any]] = bots.map { bot in
            var obj: [String: Any] = [
                "id": HostScopedThreadID.rawThreadID(from: bot.id),
                "environmentId": bot.machineID,
                "name": bot.name,
                "purpose": bot.roleSummary,
                "isMain": bot.isOwnedAgent,
                "sessionThreadId": bot.activeThreadID ?? "",
            ]
            if let face = bot.face {
                var f: [String: Any] = ["shape": face.shape, "goat": face.isGoat]
                if !face.color.isEmpty { f["color"] = face.color }
                if let img = face.imageURL { f["imageUrl"] = img }
                if let crop = face.imageCrop { f["imageCrop"] = crop }
                obj["face"] = f
            }
            return obj
        }
        let payload = LiveGoatCoreClientProjections.encodeJSON(["schemaVersion": 1, "bots": wireBots])
        guard let env = try? handle.hydrateHotShellBotsJson(scopeKey: scopeKey, payloadJson: payload, nowMs: nowMs),
              let root = LiveGoatCoreClientProjections.parseJSONObject(env.payloadJson),
              let count = root["hydratedCount"] as? Int else { return 0 }
        return count
        #else
        return lock.withLock {
            var count = 0
            for bot in bots where !bot.machineID.isEmpty {
                var st = envStates[bot.machineID] ?? EnvFallbackState()
                st.cachedBots.append(bot)
                envStates[bot.machineID] = st
                count += 1
            }
            return count
        }
        #endif
    }

    @discardableResult
    public func ingestHostFrameJSON(environmentID: String, rawFrameJSON: String, nowMs: Int64) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.ingestHostFrameJson(environmentId: environmentID, rawFrameJson: rawFrameJSON, nowMs: nowMs))?.payloadJson
        #else
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawFrameJSON),
              let type = root["type"] as? String else { return nil }
        lock.withLock {
            var st = envStates[environmentID] ?? EnvFallbackState()
            switch type {
            case "cards_reset":
                st.liveBotIDs.removeAll()
                st.botsSnapshotReady = false
            case "bot_changed":
                if let bot = root["bot"] as? [String: Any],
                   let id = (bot["botId"] as? String) ?? (bot["id"] as? String), !id.isEmpty {
                    st.liveBotIDs.insert(id)
                }
            case "bot_removed":
                if let id = root["botId"] as? String { st.liveBotIDs.remove(id) }
            case "cards_caught_up":
                st.botsSnapshotReady = true
            default:
                break // Early card_changed NEVER wipes cached bots or clears syncing (IMG_3526).
            }
            envStates[environmentID] = st
        }
        return rawFrameJSON
        #endif
    }

    public func isBotsSyncing(scopeKey: String) -> Bool {
        #if canImport(GoatClientCore)
        return (try? handle.isBotsSyncing(scopeKey: scopeKey)) ?? false
        #else
        return lock.withLock {
            if scopeKey == "__all__" || scopeKey.isEmpty {
                return envStates.values.contains { $0.isOnline && !$0.botsSnapshotReady }
            }
            guard let st = envStates[scopeKey] else { return false }
            return st.isOnline && !st.botsSnapshotReady
        }
        #endif
    }

    @discardableResult
    public func applyBotChatTabResponseJSON(environmentID: String, rawResponseJSON: String, nowMs: Int64) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.applyBotChatTabResponseJson(environmentId: environmentID, rawResponseJson: rawResponseJSON, nowMs: nowMs))?.payloadJson
        #else
        return rawResponseJSON
        #endif
    }

    @discardableResult
    public func ingestRoutinesJSON(environmentID: String, rawJSON: String) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.ingestRoutinesJson(environmentId: environmentID, rawJson: rawJSON))?.payloadJson
        #else
        return rawJSON
        #endif
    }

    @discardableResult
    public func ingestThreadPageJSON(environmentID: String, threadID: String, rawPageJSON: String, canOperate: Bool) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.ingestThreadPageJson(environmentId: environmentID, threadId: threadID, rawPageJson: rawPageJSON, canOperate: canOperate))?.payloadJson
        #else
        return rawPageJSON
        #endif
    }

    @discardableResult
    public func selectChatTab(environmentID: String, botID: String, threadID: String) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.selectChatTab(environmentId: environmentID, botId: botID, threadId: threadID))?.payloadJson
        #else
        return nil
        #endif
    }

    public func projectRosterJSON(scopeKey: String, nowMs: Int64) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.projectRoster(scopeKey: scopeKey, nowMs: nowMs))?.payloadJson
        #else
        return nil
        #endif
    }

    public func projectBotSessionJSON(environmentID: String, botID: String) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.projectBotSession(environmentId: environmentID, botId: botID))?.payloadJson
        #else
        return nil
        #endif
    }

    public func projectRoutinesJSON(environmentID: String, botID: String?) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.projectRoutines(environmentId: environmentID, botId: botID))?.payloadJson
        #else
        return nil
        #endif
    }

    public func projectApprovalsJSON(environmentID: String, threadID: String) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.projectApprovals(environmentId: environmentID, threadId: threadID))?.payloadJson
        #else
        return nil
        #endif
    }

    // MARK: - Closed-Schema ClientFrame Builders (Validated Against `goat2_contracts::ClientFrame` in Rust)

    public func buildBotChatTabParamsJSON(
        reqID: String,
        clientRequestID: String,
        botID: String,
        op: String,
        threadID: String?,
        sessionThreadID: String?,
        machine: [String: Any]? = nil,
        expectedPoolOwner: [String: Any]? = nil
    ) throws -> String {
        if op == "close", let threadID, let sessionThreadID, threadID == sessionThreadID {
            throw GoatCoreError.rpcFailure(message: "The bot's main session thread cannot be closed.")
        }
        var action: [String: Any] = ["op": op]
        if let threadID, !threadID.isEmpty { action["threadId"] = threadID }
        if op == "close", let sessionThreadID, !sessionThreadID.isEmpty { action["sessionThreadId"] = sessionThreadID }
        var req: [String: Any] = [
            "schemaVersion": 1, "kind": "bot_chat_tab",
            "reqId": reqID, "clientRequestId": clientRequestID,
            "botId": botID, "action": action,
        ]
        if let machine { req["machine"] = machine }
        if let expectedPoolOwner { req["expectedPoolOwner"] = expectedPoolOwner }
        return try buildClientFrameParamsJSON(request: req, fallbackParams: {
            var p: [String: Any] = ["botId": botID, "action": op == "close" ? ["op": "close", "threadId": threadID ?? ""] : (threadID.map { ["op": op, "threadId": $0] } ?? ["op": op])]
            if let machine { p["machine"] = machine }
            if let expectedPoolOwner { p["expectedPoolOwner"] = expectedPoolOwner }
            return p
        })
    }

    public func buildResetBotMemoryParamsJSON(
        reqID: String,
        clientRequestID: String,
        botID: String,
        machine: [String: Any]? = nil,
        expectedPoolOwner: [String: Any]? = nil
    ) throws -> String {
        var req: [String: Any] = [
            "schemaVersion": 1, "kind": "reset_bot_memory",
            "reqId": reqID, "clientRequestId": clientRequestID, "botId": botID,
        ]
        if let machine { req["machine"] = machine }
        if let expectedPoolOwner { req["expectedPoolOwner"] = expectedPoolOwner }
        return try buildClientFrameParamsJSON(request: req, fallbackParams: {
            var p: [String: Any] = ["botId": botID]
            if let machine { p["machine"] = machine }
            if let expectedPoolOwner { p["expectedPoolOwner"] = expectedPoolOwner }
            return p
        })
    }

    public func buildClearSessionParamsJSON(
        reqID: String,
        clientRequestID: String,
        threadID: String,
        reason: String = "bot_session_reset",
        machine: [String: Any]? = nil
    ) throws -> String {
        var req: [String: Any] = [
            "schemaVersion": 1, "kind": "clear_session",
            "reqId": reqID, "clientRequestId": clientRequestID,
            "threadId": threadID, "reason": reason,
        ]
        if let machine { req["machine"] = machine }
        return try buildClientFrameParamsJSON(request: req, fallbackParams: {
            var p: [String: Any] = ["threadId": threadID, "reason": reason]
            if let machine { p["machine"] = machine }
            return p
        })
    }

    public func buildRespondApprovalParamsJSON(
        reqID: String,
        clientRequestID: String,
        threadID: String,
        requestID: String,
        decision: String,
        machine: [String: Any]? = nil
    ) throws -> String {
        var req: [String: Any] = [
            "schemaVersion": 1, "kind": "respond_approval",
            "reqId": reqID, "clientRequestId": clientRequestID,
            "threadId": threadID, "requestId": requestID, "decision": decision,
        ]
        if let machine { req["machine"] = machine }
        return try buildClientFrameParamsJSON(request: req, fallbackParams: {
            var p: [String: Any] = ["threadId": threadID, "requestId": requestID, "outcome": decision]
            if let machine { p["machine"] = machine }
            return p
        })
    }

    private func buildClientFrameParamsJSON(
        request: [String: Any],
        fallbackParams: () -> [String: Any]
    ) throws -> String {
        #if canImport(GoatClientCore)
        do {
            let env = try handle.buildClientFrameJson(requestJson: LiveGoatCoreClientProjections.encodeJSON(request))
            if let root = LiveGoatCoreClientProjections.parseJSONObject(env.payloadJson),
               let paramsJSON = root["paramsJson"] as? String {
                return paramsJSON
            }
        } catch let ffiError as GoatClientCore.FfiBotSessionError {
            throw Self.mapFfiError(ffiError)
        }
        #endif
        return LiveGoatCoreClientProjections.encodeJSON(fallbackParams())
    }

    #if canImport(GoatClientCore)
    private static func mapFfiError(_ error: GoatClientCore.FfiBotSessionError) -> GoatCoreError {
        switch error {
        case .InvalidInput(_, let reason):
            return .rpcFailure(message: reason)
        case .InvalidJson(let reason):
            return .rpcFailure(message: "Invalid bot session payload: \(reason)")
        case .UnsupportedSchemaVersion(let version):
            return .rpcFailure(message: "Unsupported bot session schema version (\(version)).")
        case .BotNotFound(_, let botId):
            return .rpcFailure(message: "Bot \(botId) was not found on this host.")
        case .CannotCloseSessionThread(_):
            return .rpcFailure(message: "Primary bot session thread cannot be closed.")
        case .ContractViolation(let reason):
            return .rpcFailure(message: reason)
        case .Poisoned:
            return .rpcFailure(message: "Bot session state unavailable. Reconnecting now.")
        }
    }
    #endif
}
