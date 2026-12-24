import Foundation

/// Live PAR-12 Secondary Settings RPCs (`GoatSecondarySettingsClientProtocol`)
/// across `LiveGoatCoreClient`, `CutoverGatedGoatCoreClient`, and `DeferredLiveGoatCoreClient`.
extension LiveGoatCoreClient: GoatSecondarySettingsClientProtocol {
    private func performEnvSettingsRPC(
        environmentID: String,
        method: String,
        params: [String: Any] = [:]
    ) async throws -> [String: Any] {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let paramsJSON = params.isEmpty ? "{}" : LiveGoatCoreClientProjections.encodeJSON(params)
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: method, paramsJSON: paramsJSON, clientRequestID: UUID().uuidString
        )
        return LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
    }

    public func rotateWebhookToken(environmentID: String, scheduledTaskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty else { throw GoatCoreError.rpcFailure(message: "Scheduled task ID cannot be empty.") }
        let root = try await performEnvSettingsRPC(
            environmentID: environmentID, method: "rotate_webhook_token", params: ["scheduledTaskId": trimmedTaskID]
        )
        if let rotation = root["scheduledTaskWebhookRotation"] as? [String: Any],
           let taskObj = rotation["task"] as? [String: Any] {
            let decoded = try Self.decodeScheduledTask(taskObj)
            let alreadyRevealed = (rotation["secretAlreadyRevealed"] as? Bool) ?? false
            return GoatScheduledTaskWebhookRotationResult(
                task: decoded,
                webhookSecretOnce: alreadyRevealed ? nil : (rotation["webhookSecretOnce"] as? String),
                secretAlreadyRevealed: alreadyRevealed
            )
        }
        guard let taskObj = root["scheduledTask"] as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: "Host returned an unexpected rotate_webhook_token response.")
        }
        return GoatScheduledTaskWebhookRotationResult(
            task: try Self.decodeScheduledTask(taskObj),
            webhookSecretOnce: root["webhookSecretOnce"] as? String,
            secretAlreadyRevealed: (root["secretAlreadyRevealed"] as? Bool) ?? false
        )
    }

    public func listWebhookDeliveries(environmentID: String, scheduledTaskID: String, deliveryID: String? = nil) async throws -> [WebhookDeliveryRecord] {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty else { throw GoatCoreError.rpcFailure(message: "Scheduled task ID cannot be empty.") }
        var payload: [String: Any] = ["scheduledTaskId": trimmedTaskID]
        if let deliveryID = deliveryID?.trimmingCharacters(in: .whitespacesAndNewlines), !deliveryID.isEmpty {
            payload["deliveryId"] = deliveryID
        }
        let root = try await performEnvSettingsRPC(environmentID: environmentID, method: "list_webhook_deliveries", params: payload)
        return ((root["webhookDeliveries"] as? [[String: Any]]) ?? []).compactMap(Self.parseWebhookDelivery)
    }

    public func replayWebhookDelivery(environmentID: String, scheduledTaskID: String, deliveryID: String) async throws -> WebhookDeliveryActionResult {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedDeliveryID = deliveryID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty, !trimmedDeliveryID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Scheduled task ID and delivery ID are required.")
        }
        let root = try await performEnvSettingsRPC(
            environmentID: environmentID, method: "replay_webhook_delivery",
            params: ["scheduledTaskId": trimmedTaskID, "deliveryId": trimmedDeliveryID]
        )
        return WebhookDeliveryActionResult(deliveryID: (root["webhookDeliveryId"] as? String) ?? trimmedDeliveryID)
    }

    public func testWebhookTask(environmentID: String, scheduledTaskID: String, body: String? = nil) async throws -> WebhookDeliveryActionResult {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty else { throw GoatCoreError.rpcFailure(message: "Scheduled task ID cannot be empty.") }
        var payload: [String: Any] = ["scheduledTaskId": trimmedTaskID]
        if let body { payload["body"] = body }
        let root = try await performEnvSettingsRPC(environmentID: environmentID, method: "test_webhook_task", params: payload)
        return WebhookDeliveryActionResult(deliveryID: (root["webhookDeliveryId"] as? String) ?? "")
    }

    public func listAppEventCatalog(environmentID: String) async throws -> [AppEventCatalogRecord] {
        let root = try await performEnvSettingsRPC(environmentID: environmentID, method: "list_app_event_catalog")
        return ((root["appEventCatalog"] as? [[String: Any]]) ?? []).compactMap { item in
            guard let provider = item["provider"] as? String,
                  let connectionID = item["connectionId"] as? String,
                  let label = item["label"] as? String else { return nil }
            return AppEventCatalogRecord(
                provider: provider, connectionID: connectionID, accountID: item["accountId"] as? String,
                label: label, eventTypes: (item["eventTypes"] as? [String]) ?? [],
                transport: (item["transport"] as? String) ?? "", available: (item["available"] as? Bool) ?? false,
                unavailableReason: item["unavailableReason"] as? String
            )
        }
    }

    public func listAppEventAttempts(environmentID: String, scheduledTaskID: String) async throws -> [AppEventAttemptRecord] {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty else { throw GoatCoreError.rpcFailure(message: "Scheduled task ID cannot be empty.") }
        let root = try await performEnvSettingsRPC(
            environmentID: environmentID, method: "list_app_event_attempts", params: ["scheduledTaskId": trimmedTaskID]
        )
        return ((root["appEventAttempts"] as? [[String: Any]]) ?? []).compactMap(Self.parseAppEventAttempt)
    }

    public func testAppEventTask(environmentID: String, scheduledTaskID: String, text: String? = nil) async throws -> AppEventAttemptRecord {
        let trimmedTaskID = scheduledTaskID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTaskID.isEmpty else { throw GoatCoreError.rpcFailure(message: "Scheduled task ID cannot be empty.") }
        var payload: [String: Any] = ["scheduledTaskId": trimmedTaskID]
        if let text { payload["text"] = text }
        let root = try await performEnvSettingsRPC(environmentID: environmentID, method: "test_app_event_task", params: payload)
        if let attemptObj = root["appEventAttempt"] as? [String: Any], let parsed = Self.parseAppEventAttempt(attemptObj) {
            return parsed
        }
        return AppEventAttemptRecord(
            id: UUID().uuidString, taskID: trimmedTaskID, provider: "", eventType: "test",
            receivedAt: "", outcome: "accepted", summary: text
        )
    }

    public func listComputerUseApps(threadID: String) async throws -> ComputerUseAppsSnapshot {
        let (envID, wireThreadID) = try resolveDirectOneHopThreadTarget(threadID: threadID, operation: "list_computer_use_apps")
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: "list_computer_use_apps",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["threadId": wireThreadID]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseComputerUseApps(from: (root["computerUseApps"] as? [String: Any]) ?? root, fallbackThreadID: wireThreadID)
    }

    public func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        let root = try await performEnvSettingsRPC(environmentID: environmentID, method: "resume_computer_use")
        let stateObj = (root["computerUseState"] as? [String: Any]) ?? root
        return ComputerUseControlSnapshot(
            emergencyStopped: (stateObj["emergencyStopped"] as? Bool) ?? (stateObj["stopped"] as? Bool) ?? false,
            reason: stateObj["reason"] as? String,
            stoppedAtMs: LiveGoatCoreClientProjections.uint64Value(stateObj["stoppedAt"])
        )
    }

    public func revokeComputerUseApp(threadID: String, app: String) async throws -> ComputerUseAppsSnapshot {
        let trimmedApp = app.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedApp.isEmpty else { throw GoatCoreError.rpcFailure(message: "App name cannot be empty for revoke_computer_use_app.") }
        let (envID, wireThreadID) = try resolveDirectOneHopThreadTarget(threadID: threadID, operation: "revoke_computer_use_app")
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: "revoke_computer_use_app",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["threadId": wireThreadID, "app": trimmedApp]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseComputerUseApps(from: (root["computerUseApps"] as? [String: Any]) ?? root, fallbackThreadID: wireThreadID)
    }

    public func rescanGlobalSkills(
        environmentID: String, threadID: String? = nil, cwd: String? = nil, includeBuiltIn: Bool? = nil
    ) async throws -> GlobalSkillsInventorySnapshot {
        try await rescanGlobalSkills(environmentID: environmentID, threadID: threadID, cwd: cwd, includeBuiltIn: includeBuiltIn, machine: nil)
    }

    /// `machine` is the computer of a thread behind this one.
    func rescanGlobalSkills(
        environmentID: String, threadID: String?, cwd: String? = nil, includeBuiltIn: Bool?, machine: [String: Any]?
    ) async throws -> GlobalSkillsInventorySnapshot {
        var payload: [String: Any] = [:]
        if let machine { payload["machine"] = machine }
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty { payload["threadId"] = Self.unwrapWireThreadID(tid) }
        if let cwd = cwd?.trimmingCharacters(in: .whitespacesAndNewlines), !cwd.isEmpty { payload["cwd"] = cwd }
        if let includeBuiltIn { payload["includeBuiltIn"] = includeBuiltIn }
        let root = try await performEnvSettingsRPC(environmentID: environmentID, method: "rescan_global_skills", params: payload)
        let invObj = (root["globalSkills"] as? [String: Any]) ?? root
        let skills: [GlobalSkillRecord] = ((invObj["skills"] as? [[String: Any]]) ?? []).compactMap { item in
            guard let name = item["name"] as? String, !name.isEmpty else { return nil }
            return GlobalSkillRecord(
                name: name, path: (item["path"] as? String) ?? "", scope: (item["scope"] as? String) ?? "global",
                enabled: (item["enabled"] as? Bool) ?? true, displayName: item["displayName"] as? String,
                description: item["description"] as? String, slug: item["slug"] as? String, pluginName: item["pluginName"] as? String
            )
        }
        return GlobalSkillsInventorySnapshot(globalSkillsDir: (invObj["globalSkillsDir"] as? String) ?? "", skills: skills)
    }

    public func listBotNotes(environmentID: String, botID: String) async throws -> BotNotesSnapshot {
        let trimmedBotID = botID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedBotID.isEmpty else { throw GoatCoreError.rpcFailure(message: "Bot ID cannot be empty for list_bot_notes.") }
        let root = try await performEnvSettingsRPC(environmentID: environmentID, method: "list_bot_notes", params: ["botId": trimmedBotID])
        return Self.parseBotNotesSnapshot(from: (root["notes"] as? [String: Any]) ?? root)
    }

    public func writeBotNotes(
        environmentID: String, botID: String, text: String, expectedRevision: String? = nil
    ) async throws -> BotNotesSnapshot {
        let trimmedBotID = botID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedBotID.isEmpty else { throw GoatCoreError.rpcFailure(message: "Bot ID cannot be empty for write_bot_notes.") }
        var payload: [String: Any] = ["botId": trimmedBotID, "text": text]
        if let rev = expectedRevision?.trimmingCharacters(in: .whitespacesAndNewlines), !rev.isEmpty { payload["expectedRevision"] = rev }
        let root = try await performEnvSettingsRPC(environmentID: environmentID, method: "write_bot_notes", params: payload)
        return Self.parseBotNotesSnapshot(from: (root["notes"] as? [String: Any]) ?? root)
    }

    public func fleetUpdateCheck(
        environmentID: String, includeRuntimes: Bool? = nil, force: Bool? = nil, hosts: [String]? = nil
    ) async throws -> FleetUpdateCheckSnapshot {
        var payload: [String: Any] = ["hosts": hosts ?? ["local"]]
        if let includeRuntimes { payload["includeRuntimes"] = includeRuntimes }
        if let force { payload["force"] = force }
        let root = try await performEnvSettingsRPC(environmentID: environmentID, method: "fleet_update_check", params: payload)
        let checkObj = (root["fleetUpdateCheck"] as? [String: Any]) ?? root
        return FleetUpdateCheckSnapshot(
            checkedAt: (checkObj["checkedAt"] as? String) ?? "",
            checkingMore: (checkObj["checkingMore"] as? Bool) ?? false,
            timedOutHosts: (checkObj["timedOutHosts"] as? [String]) ?? [],
            hostErrorCount: ((checkObj["errors"] as? [[String: Any]]) ?? []).count
                + Self.failedCheckCount(checkObj["appAndServers"]) + Self.failedCheckCount(checkObj["runtimes"]),
            serverUpdateCount: Self.availableUpdateCount(checkObj["appAndServers"]),
            runtimeUpdateCount: Self.availableUpdateCount(checkObj["runtimes"])
        )
    }

    /// The host lists every server and runtime, current ones too (fleet_updater/entries.rs build_server_entry).
    private static func availableUpdateCount(_ entries: Any?) -> Int {
        ((entries as? [[String: Any]]) ?? []).count { ($0["updateAvailable"] as? Bool) == true }
    }

    /// Rows whose version lookup failed. The host puts these in the row's reason, not in errors
    /// (fleet_updater/live_backend.rs and live_backend_ops.rs, web updateEverything.logic.ts:212-217).
    /// latest_version_no_feed is left out: that runtime never has a version to compare.
    private static func failedCheckCount(_ entries: Any?) -> Int {
        let reasons: Set<String> = [
            "unable to determine latest release version", "unable to determine running server version",
            "latest_version_unknown", "latest_version_feed_unreachable", "latest_version_platform_unknown",
        ]
        return ((entries as? [[String: Any]]) ?? []).count { ($0["reason"] as? String).map(reasons.contains) == true }
    }

    private static func parseWebhookDelivery(_ item: [String: Any]) -> WebhookDeliveryRecord? {
        guard let id = item["id"] as? String, !id.isEmpty else { return nil }
        return WebhookDeliveryRecord(
            id: id, taskID: (item["taskId"] as? String) ?? "", receivedAt: (item["receivedAt"] as? String) ?? "",
            method: (item["method"] as? String) ?? "POST", contentType: item["contentType"] as? String,
            bodyBytes: LiveGoatCoreClientProjections.uint64Value(item["bodyBytes"]) ?? 0,
            outcome: (item["outcome"] as? String) ?? "", signatureVerified: (item["signatureVerified"] as? Bool) ?? false,
            pendingWindow: item["pendingWindow"] as? Bool, firingAccepted: item["firingAccepted"] as? Bool,
            missingFields: (item["missingFields"] as? [String]) ?? [], error: item["error"] as? String,
            query: item["query"] as? String, headers: item["headers"] as? [String: String],
            body: item["body"] as? String, bodyTruncated: item["bodyTruncated"] as? Bool,
            renderedPrompt: item["renderedPrompt"] as? String
        )
    }

    private static func parseAppEventAttempt(_ item: [String: Any]) -> AppEventAttemptRecord? {
        guard let id = item["id"] as? String, !id.isEmpty else { return nil }
        return AppEventAttemptRecord(
            id: id, taskID: (item["taskId"] as? String) ?? "", provider: (item["provider"] as? String) ?? "",
            eventType: (item["eventType"] as? String) ?? "", receivedAt: (item["receivedAt"] as? String) ?? "",
            outcome: (item["outcome"] as? String) ?? "", reason: item["reason"] as? String,
            firingID: item["firingId"] as? String, summary: item["summary"] as? String
        )
    }

    private static func parseComputerUseApps(from obj: [String: Any], fallbackThreadID: String) -> ComputerUseAppsSnapshot {
        ComputerUseAppsSnapshot(
            threadID: (obj["threadId"] as? String) ?? fallbackThreadID,
            apps: ((obj["apps"] as? [[String: Any]]) ?? []).compactMap { $0["app"] as? String }
        )
    }

    private static func parseBotNotesSnapshot(from obj: [String: Any]) -> BotNotesSnapshot {
        let entries: [BotNoteEntry] = ((obj["notes"] as? [[String: Any]]) ?? []).compactMap { item in
            guard let text = item["text"] as? String else { return nil }
            return BotNoteEntry(
                index: LiveGoatCoreClientProjections.uint64Value(item["index"]).map(Int.init) ?? 0,
                date: item["date"] as? String, text: text,
                replaces: item["replaces"] as? String,
                replacedBy: LiveGoatCoreClientProjections.uint64Value(item["replacedBy"]).map(Int.init)
            )
        }
        return BotNotesSnapshot(revision: obj["revision"] as? String, notes: entries, truncated: (obj["truncated"] as? Bool) ?? false)
    }
}

extension CutoverGatedGoatCoreClient: GoatSecondarySettingsClientProtocol {
    private func forwardSec<T: Sendable>(_ label: String, _ op: String, _ call: @Sendable (any GoatSecondarySettingsClientProtocol) async throws -> T) async throws -> T {
        try await gated(label) { underlying in
            guard let sec = underlying as? any GoatSecondarySettingsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: op)
            }
            return try await call(sec)
        }
    }
    public func rotateWebhookToken(environmentID: String, scheduledTaskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        try await forwardSec("rotating webhook token", "rotateWebhookToken") { try await $0.rotateWebhookToken(environmentID: environmentID, scheduledTaskID: scheduledTaskID) }
    }
    public func listWebhookDeliveries(environmentID: String, scheduledTaskID: String, deliveryID: String?) async throws -> [WebhookDeliveryRecord] {
        try await forwardSec("loading webhook deliveries", "listWebhookDeliveries") { try await $0.listWebhookDeliveries(environmentID: environmentID, scheduledTaskID: scheduledTaskID, deliveryID: deliveryID) }
    }
    public func replayWebhookDelivery(environmentID: String, scheduledTaskID: String, deliveryID: String) async throws -> WebhookDeliveryActionResult {
        try await forwardSec("replaying webhook delivery", "replayWebhookDelivery") { try await $0.replayWebhookDelivery(environmentID: environmentID, scheduledTaskID: scheduledTaskID, deliveryID: deliveryID) }
    }
    public func testWebhookTask(environmentID: String, scheduledTaskID: String, body: String?) async throws -> WebhookDeliveryActionResult {
        try await forwardSec("testing webhook task", "testWebhookTask") { try await $0.testWebhookTask(environmentID: environmentID, scheduledTaskID: scheduledTaskID, body: body) }
    }
    public func listAppEventCatalog(environmentID: String) async throws -> [AppEventCatalogRecord] {
        try await forwardSec("loading app event catalog", "listAppEventCatalog") { try await $0.listAppEventCatalog(environmentID: environmentID) }
    }
    public func listAppEventAttempts(environmentID: String, scheduledTaskID: String) async throws -> [AppEventAttemptRecord] {
        try await forwardSec("loading app event attempts", "listAppEventAttempts") { try await $0.listAppEventAttempts(environmentID: environmentID, scheduledTaskID: scheduledTaskID) }
    }
    public func testAppEventTask(environmentID: String, scheduledTaskID: String, text: String?) async throws -> AppEventAttemptRecord {
        try await forwardSec("testing app event task", "testAppEventTask") { try await $0.testAppEventTask(environmentID: environmentID, scheduledTaskID: scheduledTaskID, text: text) }
    }
    public func listComputerUseApps(threadID: String) async throws -> ComputerUseAppsSnapshot {
        try await forwardSec("loading computer use apps", "listComputerUseApps") { try await $0.listComputerUseApps(threadID: threadID) }
    }
    public func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        try await forwardSec("resuming computer use", "resumeComputerUse") { try await $0.resumeComputerUse(environmentID: environmentID) }
    }
    public func revokeComputerUseApp(threadID: String, app: String) async throws -> ComputerUseAppsSnapshot {
        try await forwardSec("revoking computer use app", "revokeComputerUseApp") { try await $0.revokeComputerUseApp(threadID: threadID, app: app) }
    }
    public func rescanGlobalSkills(environmentID: String, threadID: String?, cwd: String?, includeBuiltIn: Bool?) async throws -> GlobalSkillsInventorySnapshot {
        try await forwardSec("rescanning global skills", "rescanGlobalSkills") { try await $0.rescanGlobalSkills(environmentID: environmentID, threadID: threadID, cwd: cwd, includeBuiltIn: includeBuiltIn) }
    }
    public func listBotNotes(environmentID: String, botID: String) async throws -> BotNotesSnapshot {
        try await forwardSec("loading bot notes", "listBotNotes") { try await $0.listBotNotes(environmentID: environmentID, botID: botID) }
    }
    public func writeBotNotes(environmentID: String, botID: String, text: String, expectedRevision: String?) async throws -> BotNotesSnapshot {
        try await forwardSec("writing bot notes", "writeBotNotes") { try await $0.writeBotNotes(environmentID: environmentID, botID: botID, text: text, expectedRevision: expectedRevision) }
    }
    public func fleetUpdateCheck(environmentID: String, includeRuntimes: Bool?, force: Bool?, hosts: [String]?) async throws -> FleetUpdateCheckSnapshot {
        try await forwardSec("checking fleet updates", "fleetUpdateCheck") { try await $0.fleetUpdateCheck(environmentID: environmentID, includeRuntimes: includeRuntimes, force: force, hosts: hosts) }
    }
}

extension DeferredLiveGoatCoreClient: GoatSecondarySettingsClientProtocol {
    private func secClient(_ op: String) throws -> any GoatSecondarySettingsClientProtocol {
        guard let sec = resolveForPenPairing() as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: op)
        }
        return sec
    }
    func rotateWebhookToken(environmentID: String, scheduledTaskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        try await secClient("rotateWebhookToken").rotateWebhookToken(environmentID: environmentID, scheduledTaskID: scheduledTaskID)
    }
    func listWebhookDeliveries(environmentID: String, scheduledTaskID: String, deliveryID: String?) async throws -> [WebhookDeliveryRecord] {
        try await secClient("listWebhookDeliveries").listWebhookDeliveries(environmentID: environmentID, scheduledTaskID: scheduledTaskID, deliveryID: deliveryID)
    }
    func replayWebhookDelivery(environmentID: String, scheduledTaskID: String, deliveryID: String) async throws -> WebhookDeliveryActionResult {
        try await secClient("replayWebhookDelivery").replayWebhookDelivery(environmentID: environmentID, scheduledTaskID: scheduledTaskID, deliveryID: deliveryID)
    }
    func testWebhookTask(environmentID: String, scheduledTaskID: String, body: String?) async throws -> WebhookDeliveryActionResult {
        try await secClient("testWebhookTask").testWebhookTask(environmentID: environmentID, scheduledTaskID: scheduledTaskID, body: body)
    }
    func listAppEventCatalog(environmentID: String) async throws -> [AppEventCatalogRecord] {
        try await secClient("listAppEventCatalog").listAppEventCatalog(environmentID: environmentID)
    }
    func listAppEventAttempts(environmentID: String, scheduledTaskID: String) async throws -> [AppEventAttemptRecord] {
        try await secClient("listAppEventAttempts").listAppEventAttempts(environmentID: environmentID, scheduledTaskID: scheduledTaskID)
    }
    func testAppEventTask(environmentID: String, scheduledTaskID: String, text: String?) async throws -> AppEventAttemptRecord {
        try await secClient("testAppEventTask").testAppEventTask(environmentID: environmentID, scheduledTaskID: scheduledTaskID, text: text)
    }
    func listComputerUseApps(threadID: String) async throws -> ComputerUseAppsSnapshot {
        try await secClient("listComputerUseApps").listComputerUseApps(threadID: threadID)
    }
    func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        try await secClient("resumeComputerUse").resumeComputerUse(environmentID: environmentID)
    }
    func revokeComputerUseApp(threadID: String, app: String) async throws -> ComputerUseAppsSnapshot {
        try await secClient("revokeComputerUseApp").revokeComputerUseApp(threadID: threadID, app: app)
    }
    func rescanGlobalSkills(environmentID: String, threadID: String?, cwd: String?, includeBuiltIn: Bool?) async throws -> GlobalSkillsInventorySnapshot {
        try await secClient("rescanGlobalSkills").rescanGlobalSkills(environmentID: environmentID, threadID: threadID, cwd: cwd, includeBuiltIn: includeBuiltIn)
    }
    func listBotNotes(environmentID: String, botID: String) async throws -> BotNotesSnapshot {
        try await secClient("listBotNotes").listBotNotes(environmentID: environmentID, botID: botID)
    }
    func writeBotNotes(environmentID: String, botID: String, text: String, expectedRevision: String?) async throws -> BotNotesSnapshot {
        try await secClient("writeBotNotes").writeBotNotes(environmentID: environmentID, botID: botID, text: text, expectedRevision: expectedRevision)
    }
    func fleetUpdateCheck(environmentID: String, includeRuntimes: Bool?, force: Bool?, hosts: [String]?) async throws -> FleetUpdateCheckSnapshot {
        try await secClient("fleetUpdateCheck").fleetUpdateCheck(environmentID: environmentID, includeRuntimes: includeRuntimes, force: force, hosts: hosts)
    }
}
