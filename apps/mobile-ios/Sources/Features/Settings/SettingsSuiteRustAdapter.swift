import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public enum RustSettingsSuiteError: Error, Sendable, Equatable {
    case invalidInput(field: String, reason: String)
    case invalidJSON(reason: String)
    case serializationFailed(reason: String)
}

public enum RustSettingsSection: String, Sendable, Equatable, CaseIterable {
    case providerAccounts = "provider_accounts", skills, mcpServers = "mcp_servers", scheduledTasks = "scheduled_tasks"
    case webhooks, appEvents = "app_events", computerUse = "computer_use", notifications
    case botNotes = "bot_notes", fleetUpdate = "fleet_update", appearance, proactive

    #if canImport(GoatClientCore)
    var ffiValue: GoatClientCore.FfiSettingsSection {
        switch self {
        case .providerAccounts: .providerAccounts
        case .skills: .skills
        case .mcpServers: .mcpServers
        case .scheduledTasks: .scheduledTasks
        case .webhooks: .webhooks
        case .appEvents: .appEvents
        case .computerUse: .computerUse
        case .notifications: .notifications
        case .botNotes: .botNotes
        case .fleetUpdate: .fleetUpdate
        case .appearance: .appearance
        case .proactive: .proactive
        }
    }
    #endif
}

public struct RustSettingsMachineRef: Sendable, Equatable {
    public let nodeID: String, name: String
    public init(nodeID: String, name: String) { self.nodeID = nodeID; self.name = name }
    #if canImport(GoatClientCore)
    var ffiValue: GoatClientCore.FfiSettingsMachineRef { GoatClientCore.FfiSettingsMachineRef(nodeId: nodeID, name: name) }
    #else
    var jsonDict: [String: String] { ["nodeId": nodeID, "name": name] }
    #endif
}

public struct RustSettingsSnapshotEnvelope: Sendable, Equatable {
    public let schemaVersion: Int32
    public let environmentID: String
    public let revision: Int64
    public let payloadJSON: String
    #if canImport(GoatClientCore)
    init(_ ffi: GoatClientCore.FfiSettingsSnapshotEnvelope) {
        schemaVersion = ffi.schemaVersion; environmentID = ffi.environmentId; revision = ffi.revision; payloadJSON = ffi.payloadJson
    }
    #endif
    public init(schemaVersion: Int32, environmentID: String, revision: Int64, payloadJSON: String) {
        self.schemaVersion = schemaVersion; self.environmentID = environmentID; self.revision = revision; self.payloadJSON = payloadJSON
    }
}

public struct RustSettingsFrameEnvelope: Sendable, Equatable {
    public let schemaVersion: Int32
    public let frameType, reqID, clientRequestID, frameJSON: String
    #if canImport(GoatClientCore)
    init(_ ffi: GoatClientCore.FfiSettingsFrameEnvelope) {
        schemaVersion = ffi.schemaVersion; frameType = ffi.frameType; reqID = ffi.reqId
        clientRequestID = ffi.clientRequestId; frameJSON = ffi.frameJson
    }
    #endif
    public init(schemaVersion: Int32, frameType: String, reqID: String, clientRequestID: String, frameJSON: String) {
        self.schemaVersion = schemaVersion; self.frameType = frameType; self.reqID = reqID
        self.clientRequestID = clientRequestID; self.frameJSON = frameJSON
    }
}

/// Thin adapter over Rust `SettingsSuiteStoreHandle` (`crates/goat2-client-ffi/src/domains_parity_ffi/settings_suite.rs`).
public final class RustSettingsSuiteStore: @unchecked Sendable {
    public static let shared = RustSettingsSuiteStore()
    #if canImport(GoatClientCore)
    private let handle = GoatClientCore.SettingsSuiteStoreHandle()
    #else
    private let lock = NSLock()
    private var revisions: [String: Int64] = [:]
    private var sectionsByEnv: [String: [String: Any]] = [:]
    #endif

    public init() {}

    public func schemaVersion() -> Int32 {
        #if canImport(GoatClientCore)
        handle.schemaVersion()
        #else
        1
        #endif
    }

    public func listEnvironments() throws -> [String] {
        #if canImport(GoatClientCore)
        try handle.listEnvironments()
        #else
        lock.withLock { revisions.keys.sorted() }
        #endif
    }

    public func revision(environmentID: String) throws -> Int64 {
        #if canImport(GoatClientCore)
        try handle.revision(environmentId: environmentID)
        #else
        let envID = try Self.validateID(environmentID, field: "environmentId")
        return lock.withLock { revisions[envID] ?? 0 }
        #endif
    }

    @discardableResult
    public func removeEnvironment(environmentID: String) throws -> Bool {
        #if canImport(GoatClientCore)
        try handle.removeEnvironment(environmentId: environmentID)
        #else
        let envID = try Self.validateID(environmentID, field: "environmentId")
        return lock.withLock { sectionsByEnv.removeValue(forKey: envID); return revisions.removeValue(forKey: envID) != nil }
        #endif
    }

    @discardableResult
    public func hydrateSectionJSON(environmentID: String, section: RustSettingsSection, payloadJSON: String) throws -> RustSettingsSnapshotEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsSnapshotEnvelope(try handle.hydrateSectionJson(environmentId: environmentID, section: section.ffiValue, payloadJson: payloadJSON))
        #else
        if section == .notifications { return try mergeNotificationPreferencesJSON(environmentID: environmentID, patchJSON: payloadJSON) }
        let envID = try Self.validateID(environmentID, field: "environmentId")
        let parsed = try Self.parseJSONObject(payloadJSON)
        let stored: Any = (section == .webhooks) ? Self.stripWebhookSecrets(parsed) : parsed
        return try lock.withLock {
            let nextRev = (revisions[envID] ?? 0) &+ 1
            revisions[envID] = nextRev
            sectionsByEnv[envID, default: [:]][section.rawValue] = stored
            return try Self.makeSectionEnvelope(envID: envID, section: section, revision: nextRev, data: stored)
        }
        #endif
    }

    @discardableResult
    public func mergeNotificationPreferencesJSON(environmentID: String, patchJSON: String) throws -> RustSettingsSnapshotEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsSnapshotEnvelope(try handle.mergeNotificationPreferencesJson(environmentId: environmentID, patchJson: patchJSON))
        #else
        let envID = try Self.validateID(environmentID, field: "environmentId")
        let root = try Self.parseJSONObject(patchJSON)
        let patch = ((root["settings"] as? [String: Any])?["notifications"] as? [String: Any]) ?? (root["notifications"] as? [String: Any]) ?? root
        return try lock.withLock {
            var current = (sectionsByEnv[envID]?[RustSettingsSection.notifications.rawValue] as? [String: Any]) ?? [
                "turnCompleteMode": "unfocused", "phoneOnlyWhenAway": false, "awayAfterSecs": 60, "heldEscalationSecs": 30, "muteExemptNeedsYou": true, "hidePreviews": false,
            ]
            for (k, v) in patch {
                switch k {
                case "awayAfterSecs":
                    guard let s = v as? Int, (5...3600).contains(s) else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "5..=3600") }
                    current[k] = s
                case "heldEscalationSecs":
                    guard let s = v as? Int, (0...300).contains(s) else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "0..=300") }
                    current[k] = s
                case "turnCompleteMode":
                    guard let s = v as? String, TurnCompleteNotificationMode(rawValue: s) != nil else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "invalid") }
                    current[k] = s
                case "agentScope":
                    if v is NSNull { current.removeValue(forKey: k) }
                    else if let s = v as? String, AgentNotificationScope(rawValue: s) != nil { current[k] = s }
                    else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "invalid") }
                case "hidePreviews":
                    if v is NSNull { current[k] = false }
                    else if let b = v as? Bool { current[k] = b }
                    else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "bool") }
                default:
                    if v is NSNull { current.removeValue(forKey: k) } else { current[k] = v }
                }
            }
            let nextRev = (revisions[envID] ?? 0) &+ 1
            revisions[envID] = nextRev
            sectionsByEnv[envID, default: [:]][RustSettingsSection.notifications.rawValue] = current
            return try Self.makeSectionEnvelope(envID: envID, section: .notifications, revision: nextRev, data: current)
        }
        #endif
    }

    public func snapshotEnvironmentJSON(environmentID: String) throws -> RustSettingsSnapshotEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsSnapshotEnvelope(try handle.snapshotEnvironmentJson(environmentId: environmentID))
        #else
        let envID = try Self.validateID(environmentID, field: "environmentId")
        return try lock.withLock {
            let rev = revisions[envID] ?? 0
            var body = sectionsByEnv[envID] ?? [:]
            body["schemaVersion"] = 1; body["environmentId"] = envID; body["revision"] = rev
            return RustSettingsSnapshotEnvelope(schemaVersion: 1, environmentID: envID, revision: rev, payloadJSON: try Self.encodeJSON(body))
        }
        #endif
    }

    public func snapshotSectionJSON(environmentID: String, section: RustSettingsSection) throws -> RustSettingsSnapshotEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsSnapshotEnvelope(try handle.snapshotSectionJson(environmentId: environmentID, section: section.ffiValue))
        #else
        let envID = try Self.validateID(environmentID, field: "environmentId")
        return try lock.withLock {
            try Self.makeSectionEnvelope(envID: envID, section: section, revision: revisions[envID] ?? 0, data: sectionsByEnv[envID]?[section.rawValue] ?? [String: Any]())
        }
        #endif
    }

    // MARK: - 18 Closed-Schema Frame Builders (`SettingsSuiteStoreHandle`)

    public func buildRotateWebhookToken(reqID: String, clientRequestID: String, scheduledTaskID: String) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildRotateWebhookToken(reqId: reqID, clientRequestId: clientRequestID, scheduledTaskId: scheduledTaskID))
        #else
        try Self.fallbackFrame("rotate_webhook_token", reqID, clientRequestID, ["scheduledTaskId": try Self.validateID(scheduledTaskID, field: "scheduledTaskId")])
        #endif
    }

    public func buildListWebhookDeliveries(reqID: String, clientRequestID: String, scheduledTaskID: String, deliveryID: String? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildListWebhookDeliveries(reqId: reqID, clientRequestId: clientRequestID, scheduledTaskId: scheduledTaskID, deliveryId: deliveryID))
        #else
        try Self.fallbackFrame("list_webhook_deliveries", reqID, clientRequestID, Self.compact(["scheduledTaskId": try Self.validateID(scheduledTaskID, field: "scheduledTaskId"), "deliveryId": try deliveryID.map { try Self.validateID($0, field: "deliveryId") }]))
        #endif
    }

    public func buildReplayWebhookDelivery(reqID: String, clientRequestID: String, scheduledTaskID: String, deliveryID: String) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildReplayWebhookDelivery(reqId: reqID, clientRequestId: clientRequestID, scheduledTaskId: scheduledTaskID, deliveryId: deliveryID))
        #else
        try Self.fallbackFrame("replay_webhook_delivery", reqID, clientRequestID, ["scheduledTaskId": try Self.validateID(scheduledTaskID, field: "scheduledTaskId"), "deliveryId": try Self.validateID(deliveryID, field: "deliveryId")])
        #endif
    }

    public func buildTestWebhookTask(reqID: String, clientRequestID: String, scheduledTaskID: String, body: String? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildTestWebhookTask(reqId: reqID, clientRequestId: clientRequestID, scheduledTaskId: scheduledTaskID, body: body))
        #else
        try Self.fallbackFrame("test_webhook_task", reqID, clientRequestID, Self.compact(["scheduledTaskId": try Self.validateID(scheduledTaskID, field: "scheduledTaskId"), "body": body]))
        #endif
    }

    public func buildListAppEventCatalog(reqID: String, clientRequestID: String) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildListAppEventCatalog(reqId: reqID, clientRequestId: clientRequestID))
        #else
        try Self.fallbackFrame("list_app_event_catalog", reqID, clientRequestID, [:])
        #endif
    }

    public func buildListAppEventAttempts(reqID: String, clientRequestID: String, scheduledTaskID: String) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildListAppEventAttempts(reqId: reqID, clientRequestId: clientRequestID, scheduledTaskId: scheduledTaskID))
        #else
        try Self.fallbackFrame("list_app_event_attempts", reqID, clientRequestID, ["scheduledTaskId": try Self.validateID(scheduledTaskID, field: "scheduledTaskId")])
        #endif
    }

    public func buildTestAppEventTask(reqID: String, clientRequestID: String, scheduledTaskID: String, text: String? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildTestAppEventTask(reqId: reqID, clientRequestId: clientRequestID, scheduledTaskId: scheduledTaskID, text: text))
        #else
        try Self.fallbackFrame("test_app_event_task", reqID, clientRequestID, Self.compact(["scheduledTaskId": try Self.validateID(scheduledTaskID, field: "scheduledTaskId"), "text": text]))
        #endif
    }

    public func buildListComputerUseApps(reqID: String, clientRequestID: String, threadID: String, machine: RustSettingsMachineRef? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildListComputerUseApps(reqId: reqID, clientRequestId: clientRequestID, threadId: threadID, machine: machine?.ffiValue))
        #else
        try Self.fallbackFrame("list_computer_use_apps", reqID, clientRequestID, Self.compact(["threadId": try Self.validateID(threadID, field: "threadId"), "machine": machine?.jsonDict]))
        #endif
    }

    public func buildResumeComputerUse(reqID: String, clientRequestID: String, machine: RustSettingsMachineRef? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildResumeComputerUse(reqId: reqID, clientRequestId: clientRequestID, machine: machine?.ffiValue))
        #else
        try Self.fallbackFrame("resume_computer_use", reqID, clientRequestID, Self.compact(["machine": machine?.jsonDict]))
        #endif
    }

    public func buildStopComputerUse(reqID: String, clientRequestID: String, reason: String? = nil, machine: RustSettingsMachineRef? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildStopComputerUse(reqId: reqID, clientRequestId: clientRequestID, reason: reason, machine: machine?.ffiValue))
        #else
        try Self.fallbackFrame("stop_computer_use", reqID, clientRequestID, Self.compact(["reason": reason, "machine": machine?.jsonDict]))
        #endif
    }

    public func buildRevokeComputerUseApp(reqID: String, clientRequestID: String, threadID: String, app: String, machine: RustSettingsMachineRef? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildRevokeComputerUseApp(reqId: reqID, clientRequestId: clientRequestID, threadId: threadID, app: app, machine: machine?.ffiValue))
        #else
        try Self.fallbackFrame("revoke_computer_use_app", reqID, clientRequestID, Self.compact(["threadId": try Self.validateID(threadID, field: "threadId"), "app": try Self.validateID(app, field: "app"), "machine": machine?.jsonDict]))
        #endif
    }

    public func buildComputerUsePermissions(reqID: String, clientRequestID: String, machine: RustSettingsMachineRef? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildComputerUsePermissions(reqId: reqID, clientRequestId: clientRequestID, machine: machine?.ffiValue))
        #else
        try Self.fallbackFrame("computer_use_permissions", reqID, clientRequestID, Self.compact(["machine": machine?.jsonDict]))
        #endif
    }

    public func buildRescanGlobalSkills(reqID: String, clientRequestID: String, threadID: String? = nil, machine: RustSettingsMachineRef? = nil, cwd: String? = nil, includeBuiltIn: Bool? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildRescanGlobalSkills(reqId: reqID, clientRequestId: clientRequestID, threadId: threadID, machine: machine?.ffiValue, cwd: cwd, includeBuiltIn: includeBuiltIn))
        #else
        try Self.fallbackFrame("rescan_global_skills", reqID, clientRequestID, Self.compact(["threadId": try threadID.map { try Self.validateID($0, field: "threadId") }, "machine": machine?.jsonDict, "cwd": cwd, "includeBuiltIn": includeBuiltIn]))
        #endif
    }

    public func buildListBotNotes(reqID: String, clientRequestID: String, botID: String) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildListBotNotes(reqId: reqID, clientRequestId: clientRequestID, botId: botID))
        #else
        try Self.fallbackFrame("list_bot_notes", reqID, clientRequestID, ["botId": try Self.validateID(botID, field: "botId")])
        #endif
    }

    public func buildWriteBotNotes(reqID: String, clientRequestID: String, botID: String, text: String, expectedRevision: String? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildWriteBotNotes(reqId: reqID, clientRequestId: clientRequestID, botId: botID, text: text, expectedRevision: expectedRevision))
        #else
        try Self.fallbackFrame("write_bot_notes", reqID, clientRequestID, Self.compact(["botId": try Self.validateID(botID, field: "botId"), "text": text, "expectedRevision": expectedRevision]))
        #endif
    }

    public func buildFleetUpdateCheck(reqID: String, clientRequestID: String, includeRuntimes: Bool? = nil, force: Bool? = nil, hosts: [String]? = nil) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildFleetUpdateCheck(reqId: reqID, clientRequestId: clientRequestID, includeRuntimes: includeRuntimes, force: force, hosts: hosts))
        #else
        try Self.fallbackFrame("fleet_update_check", reqID, clientRequestID, Self.compact(["includeRuntimes": includeRuntimes, "force": force, "hosts": hosts]))
        #endif
    }

    public func buildReadAppearance(reqID: String, clientRequestID: String) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildReadAppearance(reqId: reqID, clientRequestId: clientRequestID))
        #else
        try Self.fallbackFrame("read_appearance", reqID, clientRequestID, [:])
        #endif
    }

    public func buildProactiveActionJSON(reqID: String, clientRequestID: String, actionJSON: String) throws -> RustSettingsFrameEnvelope {
        #if canImport(GoatClientCore)
        RustSettingsFrameEnvelope(try handle.buildProactiveActionJson(reqId: reqID, clientRequestId: clientRequestID, actionJson: actionJSON))
        #else
        let obj = try Self.parseJSONObject(actionJSON)
        let allowed: Set<String> = ["get_status", "list_briefings", "run_now", "dismiss_briefing", "mark_briefing_read", "snooze_item", "mute_source", "prepare_draft_send", "send_draft", "discard_draft", "update_discord_token", "list_audit"]
        guard let action = obj["action"] as? String, allowed.contains(action) else { throw RustSettingsSuiteError.invalidJSON(reason: "unsupported proactive action") }
        return try Self.fallbackFrame("proactive_action", reqID, clientRequestID, ["action": obj])
        #endif
    }

    // MARK: - Notification Projection Helpers

    public static func decodeHostNotificationSettings(fromSectionPayloadJSON rawJSON: String) -> HostNotificationSettings? {
        guard let root = try? JSONSerialization.jsonObject(with: Data(rawJSON.utf8)) as? [String: Any],
              let obj = (root["data"] as? [String: Any]) ?? (root["notifications"] as? [String: Any]) ?? root as [String: Any]? else { return nil }
        let quiet = (obj["quietHours"] as? [String: Any]).map {
            HostQuietHours(enabled: ($0["enabled"] as? Bool) ?? false, start: ($0["start"] as? String) ?? "22:00", end: ($0["end"] as? String) ?? "08:00", timezone: $0["timezone"] as? String)
        }
        return HostNotificationSettings(
            quietHours: quiet,
            turnCompleteMode: (obj["turnCompleteMode"] as? String).flatMap(TurnCompleteNotificationMode.init(rawValue:)) ?? .unfocused,
            phoneOnlyWhenAway: (obj["phoneOnlyWhenAway"] as? Bool) ?? false,
            awayAfterSecs: (obj["awayAfterSecs"] as? Int) ?? 60,
            heldEscalationSecs: (obj["heldEscalationSecs"] as? Int) ?? 30,
            muteExemptNeedsYou: (obj["muteExemptNeedsYou"] as? Bool) ?? true,
            agentScope: (obj["agentScope"] as? String).flatMap(AgentNotificationScope.init(rawValue:)),
            hidePreviews: (obj["hidePreviews"] as? Bool) ?? false
        )
    }

    /// Read-only outbound notification payload builder: overlays explicit `settings` over any cached
    /// unknown sibling keys in Rust without mutating the store ahead of RPC confirmation.
    public func buildHostNotificationPayload(environmentID: String, settings: HostNotificationSettings) -> [String: Any] {
        var payload: [String: Any] = [:]
        if let snap = try? snapshotSectionJSON(environmentID: environmentID, section: .notifications),
           let root = try? JSONSerialization.jsonObject(with: Data(snap.payloadJSON.utf8)) as? [String: Any],
           let existing = root["data"] as? [String: Any] {
            let known: Set<String> = ["agentScope", "quietHours", "turnCompleteMode", "phoneOnlyWhenAway", "awayAfterSecs", "heldEscalationSecs", "muteExemptNeedsYou", "hidePreviews"]
            for (k, v) in existing where !known.contains(k) { payload[k] = v }
        }
        payload["turnCompleteMode"] = settings.turnCompleteMode.rawValue
        payload["phoneOnlyWhenAway"] = settings.phoneOnlyWhenAway
        // A computer that has the newer member gets both, saying the same.
        if payload["phoneDelivery"] != nil { payload["phoneDelivery"] = settings.phoneOnlyWhenAway ? "when_away" : "always" }
        payload["awayAfterSecs"] = max(5, min(3600, settings.awayAfterSecs))
        payload["heldEscalationSecs"] = max(0, min(300, settings.heldEscalationSecs))
        payload["muteExemptNeedsYou"] = settings.muteExemptNeedsYou
        payload["hidePreviews"] = settings.hidePreviews
        if let agentScope = settings.agentScope { payload["agentScope"] = agentScope.rawValue }
        if let quiet = settings.quietHours {
            var q: [String: Any] = ["enabled": quiet.enabled, "start": quiet.start.trimmingCharacters(in: .whitespacesAndNewlines), "end": quiet.end.trimmingCharacters(in: .whitespacesAndNewlines)]
            if let tz = quiet.timezone?.trimmingCharacters(in: .whitespacesAndNewlines), !tz.isEmpty { q["timezone"] = tz }
            payload["quietHours"] = q
        }
        return payload
    }

    /// Hydrates confirmed host notification settings into Rust after a successful read or RPC reply,
    /// explicitly clearing `agentScope` or `quietHours` when absent so stale cached values never linger.
    public func hydrateConfirmedHostNotificationSettings(environmentID: String, settings: HostNotificationSettings, extraFromHost: [String: Any]? = nil) {
        var patch = buildHostNotificationPayload(environmentID: environmentID, settings: settings)
        if let extraFromHost {
            let known: Set<String> = ["agentScope", "quietHours", "turnCompleteMode", "phoneOnlyWhenAway", "awayAfterSecs", "heldEscalationSecs", "muteExemptNeedsYou", "hidePreviews"]
            for (k, v) in extraFromHost where !known.contains(k) { patch[k] = v }
        }
        if settings.agentScope == nil { patch["agentScope"] = NSNull() }
        if settings.quietHours == nil { patch["quietHours"] = NSNull() }
        if let data = try? JSONSerialization.data(withJSONObject: patch), let json = String(data: data, encoding: .utf8) {
            _ = try? mergeNotificationPreferencesJSON(environmentID: environmentID, patchJSON: json)
        }
    }

    #if !canImport(GoatClientCore)
    private static func compact(_ dict: [String: Any?]) -> [String: Any] { dict.compactMapValues { $0 } }
    private static func validateID(_ raw: String, field: String) throws -> String {
        guard !raw.isEmpty, raw.utf16.count <= 256, raw.trimmingCharacters(in: .whitespacesAndNewlines) == raw,
              !raw.unicodeScalars.contains(where: { $0.value <= 0x1F || (0x7F...0x9F).contains($0.value) }) else {
            throw RustSettingsSuiteError.invalidInput(field: field, reason: "invalid identifier")
        }
        return raw
    }
    private static func parseJSONObject(_ raw: String) throws -> [String: Any] {
        guard let obj = try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any] else { throw RustSettingsSuiteError.invalidJSON(reason: "expected JSON object") }
        return obj
    }
    private static func encodeJSON(_ obj: Any) throws -> String {
        guard JSONSerialization.isValidJSONObject(obj), let data = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]),
              let str = String(data: data, encoding: .utf8) else { throw RustSettingsSuiteError.serializationFailed(reason: "JSON encoding failed") }
        return str
    }
    private static func makeSectionEnvelope(envID: String, section: RustSettingsSection, revision: Int64, data: Any) throws -> RustSettingsSnapshotEnvelope {
        RustSettingsSnapshotEnvelope(schemaVersion: 1, environmentID: envID, revision: revision, payloadJSON: try encodeJSON([
            "schemaVersion": 1, "environmentId": envID, "section": section.rawValue, "revision": revision, "data": data,
        ]))
    }
    private static func fallbackFrame(_ type: String, _ reqID: String, _ clientRequestID: String, _ extra: [String: Any]) throws -> RustSettingsFrameEnvelope {
        let r = try validateID(reqID, field: "reqId"), c = try validateID(clientRequestID, field: "clientRequestId")
        var frame = extra; frame["type"] = type; frame["reqId"] = r; frame["clientRequestId"] = c
        return RustSettingsFrameEnvelope(schemaVersion: 1, frameType: type, reqID: r, clientRequestID: c, frameJSON: try encodeJSON(frame))
    }
    private static func stripWebhookSecrets(_ value: Any) -> Any {
        if let arr = value as? [Any] { return arr.map(stripWebhookSecrets) }
        guard let dict = value as? [String: Any] else { return value }
        var out: [String: Any] = [:]; var strippedAny = false; var strippedOnce = false
        for (k, v) in dict {
            if ["webhookSecretOnce", "webhookSecret", "secretOnce", "token"].contains(k) {
                if !(v is NSNull), (v as? String)?.isEmpty != true { strippedAny = true; if k == "webhookSecretOnce" { strippedOnce = true } }
                continue
            }
            out[k] = stripWebhookSecrets(v)
        }
        if strippedAny { out["hasRotatedSecret"] = true }
        if strippedOnce { out["secretAlreadyRevealed"] = true }
        return out
    }
    #endif
}
