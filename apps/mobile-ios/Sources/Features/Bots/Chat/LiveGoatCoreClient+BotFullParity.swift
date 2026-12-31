import CryptoKit
import Foundation

/// The bot calls behind the Pool primary card, the member editor, proactive draft replies, delegated approvals and the
/// held queue. The chat reaches them through its workspace client, as it does `GoatBotWorkClientProtocol`.
public protocol GoatBotParityClientProtocol: Sendable {
    /// The bot's live state now and on every change, from what the host already pushes. It opens no thread.
    func goatBotParityUpdates(botID: String, chatID: String) -> AsyncStream<GoatBotParityState>
    /// Names the primary computer, or goes back to Auto with nil. Returns the choice the Pool now holds.
    func goatBotSetPoolPrimary(botID: String, nodeID: String?) async throws -> String?
    func goatBotMoveHome(environmentID: String) async throws
    func goatBotRespondToChildApproval(id: String, decision: GoatBotApprovalDecision) async throws
    func goatBotResumeQueue(botID: String, chatID: String) async throws
    /// A briefing's draft replies by the cause key of the item each answers.
    func goatBotBriefingDrafts(botID: String, briefingID: String) async throws -> [String: GoatBotProactiveDraft]
    func goatBotPrepareDraft(botID: String, draftID: String) async throws -> GoatBotDraftChallenge
    func goatBotSendDraft(botID: String, challenge: GoatBotDraftChallenge, text: String) async throws
    func goatBotDiscardDraft(botID: String, draftID: String) async throws
    func goatBotMemberSource(botID: String) async throws -> GoatBotMemberEditorSource
    func goatBotSaveMember(botID: String, from saved: GoatBotMemberProfile, to edited: GoatBotMemberProfile) async throws
    func goatBotUploadMemberPhoto(botID: String, data: Data, mimeType: String) async throws -> String
}

extension LiveGoatCoreClient: GoatBotParityClientProtocol {
    // MARK: - Live state

    public func goatBotParityUpdates(botID: String, chatID: String) -> AsyncStream<GoatBotParityState> {
        let environmentID = (try? confirmedBotTarget(botID))?.transportEnvironmentID
            ?? HostScopedThreadID.parse(botID)?.environmentID ?? ""
        let hostUpdates = frames.botSettings.botWork.subscribe(environmentID: environmentID, botID: HostScopedThreadID.rawThreadID(from: botID))
        let (ticks, tick) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let observer = ParityObserver(NotificationCenter.default.addObserver(
            forName: .goatLiveWorkspaceDidChange, object: nil, queue: nil
        ) { _ in tick.yield() })
        return AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let host = Task {
                for await _ in hostUpdates { tick.yield() }
            }
            let reader = Task { [weak self] in
                var last: GoatBotParityState?
                for await _ in ticks {
                    guard let state = await self?.goatBotParityState(botID: botID, chatID: chatID) else { break }
                    if state != last { continuation.yield(state) }
                    last = state
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in
                observer.stop()
                host.cancel()
                reader.cancel()
                tick.finish()
            }
        }
    }

    private final class ParityObserver: @unchecked Sendable {
        private let token: any NSObjectProtocol
        init(_ token: any NSObjectProtocol) { self.token = token }
        func stop() { NotificationCenter.default.removeObserver(token) }
    }

    func goatBotParityState(botID: String, chatID: String) async -> GoatBotParityState {
        var state = GoatBotParityState()
        guard let target = try? confirmedBotTarget(botID) else {
            guard let home = HostScopedThreadID.parse(botID)?.environmentID else { return state }
            let machines = botSettingsMachineSnapshot()
            // An open chat on an unpaired computer needs a relay even after the roster cache has been pruned.
            state.attachmentRelayUnavailable = machines.records[home] == nil
            guard machines.records[home] != nil, machines.statuses[home] != .online else { return state }
            state.isHomeOffline = true
            state.isHomeConnecting = machines.statuses[home] == .connecting
            state.homeMove = homeMove(from: home, machines: machines)
            return state
        }
        let host = target.transportEnvironmentID
        let isMain = LiveGoatCoreClientProjections.isMainBotProfile(target.profile)
        if isMain, let brain = frames.botSettings.botWork.poolBrain(environmentID: host) {
            state.pool = brain
            state.machines = parityMachines(environmentID: host)
        }
        if isMain, chatID == target.sessionThreadID { state.briefing = pushedBriefing(environmentID: host, rawBotID: target.rawBotID) }
        state.canEditMember = !isMain && target.remoteMachine == nil
            && frames.botSettings.snapshot(for: host).canOperate(connected: true)
        state.childApprovals = childApprovals(chatID: chatID, target: target)
        state.isQueueHeld = isQueueHeld(chatID: chatID, target: target)
        let turn = frames.botSettings.botTurns.turn(environmentID: host, threadID: chatID)
        state.runStop = turn.stop
        state.collectsFollowUps = turn.collectsFollowUps
        state.unavailableModel = await unavailableModel(target)
        state.canSendDrafts = frames.botSettings.snapshot(for: host).canWriteSettings(connected: true)
        state.offersBoard = !target.sessionThreadID.isEmpty
            && frames.botSettings.botWork.offersBoards(environmentID: host, isRelayed: target.remoteMachine != nil)
        return state
    }

    /// The fleet as this computer sees it, with the computer itself.
    private func parityMachines(environmentID: String) -> [GoatBotPoolMachine] {
        let state = botSettingsMachineSnapshot()
        let own = GoatBotPoolMachine(
            id: environmentID, name: botSettingsDisplayName(for: environmentID, record: state.records[environmentID]), isOnline: true
        )
        let peers = frames.botSettings.snapshot(for: environmentID).fleetPeers.map {
            GoatBotPoolMachine(id: $0.nodeID, name: $0.name, isOnline: $0.isOnline)
        }
        return [own] + peers.filter { $0.id != environmentID }
    }

    /// Only a Pool host takes a new home from a phone (`changeBotSettingsHome`).
    private func homeMove(
        from home: String,
        machines: (order: [String], records: [String: PersistedPairedMachineRecord], activeID: String?, statuses: [String: MachineConnectionStatus])
    ) -> GoatBotHomeMove? {
        machines.order.first { id in
            let snapshot = frames.botSettings.snapshot(for: id)
            return id != home && machines.statuses[id] == .online && snapshot.poolBrainSupported && snapshot.canWriteSettings(connected: true)
                && frames.botSettings.botWork.poolBrain(environmentID: id)?.isAutomaticHub != true
        }.map { GoatBotHomeMove(environmentID: $0, label: botSettingsDisplayName(for: $0, record: machines.records[$0])) }
    }

    private func childApprovals(chatID: String, target: ConfirmedBotTarget) -> [GoatBotChildApproval] {
        let waiting = frames.liveInboxItems().filter { $0.kind == .approval }
        guard !waiting.isEmpty else { return [] }
        let live = frames.liveThreads()
        let threads = Dictionary(live.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let lineage = GoatBotThreadLineage(live, homes: [target.botEnvironmentID, target.transportEnvironmentID])
        var seen: Set<String> = []
        return waiting.compactMap { item in
            guard let thread = threads[item.threadID], HostScopedThreadID.rawThreadID(from: thread.id) != chatID else { return nil }
            guard lineage.isStarted(thread, by: [chatID]), seen.insert(item.id).inserted else { return nil }
            return GoatBotChildApproval(item: item, title: BotL10n.threadTitle(thread.title, GoatL10n.activeLocale))
        }
    }

    private func isQueueHeld(chatID: String, target: ConfirmedBotTarget) -> Bool {
        [target.botEnvironmentID, target.transportEnvironmentID].contains { environmentID in
            let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: chatID)
            guard let record = frames.threadList.lifecycleRecord(forScopedID: scoped), record.isQueuedOnHost else { return false }
            let cards = frames.lock.withLock { [frames.cardsByEnv[environmentID]?[scoped], frames.cardsByEnv[target.transportEnvironmentID]?[scoped]] }
            return cards.allSatisfy { $0?.activeRunID == nil }
        }
    }

    /// RN `goatBotModelStatus`: the chosen model must be one a ready provider offers now. A member with no model of its
    /// own uses the main bot's. A Hub-relayed bot is judged by the Hub's catalog, and an empty catalog says nothing yet.
    private func unavailableModel(_ target: ConfirmedBotTarget) async -> String? {
        let host = target.transportEnvironmentID
        let isRelayed = target.remoteMachine != nil
        let settings = frames.botSettings.snapshot(for: host)
        let catalog = isRelayed
            ? frames.catalog.liveModelsByEnvironment()[target.botEnvironmentID]?.models ?? []
            : resolvedBotModels(for: host)
        let profiles = isRelayed ? settings.remoteHubBotsByNodeID[target.botEnvironmentID] ?? [:] : settings.botsByID
        let inherited = {
            profiles.values.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
                .first(where: LiveGoatCoreClientProjections.isMainBotProfile)?["defaultModelSelection"] as? [String: Any]
        }
        guard !catalog.isEmpty,
              let selection = (target.profile["defaultModelSelection"] as? [String: Any]) ?? inherited(),
              let model = LiveGoatCoreClientBotSettingsStore.nonEmpty(selection["model"]), model != "default" else { return nil }
        let instance = LiveGoatCoreClientBotSettingsStore.nonEmpty(selection["instanceId"])
        let offered = catalog.first { option in
            option.id == model && (instance == nil || option.providerInstanceID == nil
                || option.providerInstanceID?.caseInsensitiveCompare(instance ?? "") == .orderedSame)
        }
        guard let offered else { return model }
        if offered.isUnavailable { return offered.displayName }
        // Provider states are kept for paired computers only. Reading them sends nothing.
        guard !isRelayed, let provider = instance ?? offered.providerInstanceID,
              let status = (try? await loadProviderAccounts(environmentID: host))?.providers.first(where: { $0.instanceID == provider })?.status
        else { return nil }
        return status == "ready" ? nil : offered.displayName
    }

    // MARK: - Pool and home

    public func goatBotSetPoolPrimary(botID: String, nodeID: String?) async throws -> String? {
        let target = try confirmedBotTarget(botID)
        let host = try requireWritableBotSettingsEnvironment(
            target.transportEnvironmentID, message: "Permission required to change the primary computer."
        )
        let raw = try await performCanonicalRPC(
            environmentID: host,
            method: "pool_primary_set",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(nodeID.map { ["primary": $0] } ?? [:]),
            clientRequestID: UUID().uuidString
        )
        let answer = LiveGoatCoreClientProjections.parseJSONObject(raw)?["poolPrimary"] as? [String: Any]
        let chosen = LiveGoatCoreClientBotSettingsStore.parseNodeID(answer?["primarySet"])
        let pool = botSettingsMachineSnapshot().order.filter { frames.botSettings.snapshot(for: $0).poolBrainSupported }
        frames.botSettings.updateHostReportedPoolPrimary(environmentIDs: pool, primarySet: chosen)
        notifyWorkspaceChanged()
        return chosen
    }

    public func goatBotMoveHome(environmentID: String) async throws {
        try await changeBotSettingsHome(environmentID: environmentID)
    }

    // MARK: - Delegated approvals and the held queue

    public func goatBotRespondToChildApproval(id: String, decision: GoatBotApprovalDecision) async throws {
        let action: InboxDecisionAction = switch decision {
        case .accept: .approve
        case .acceptForSession: .approveForSession
        case .acceptAlways: .approveAlways
        case .decline: .deny
        case .cancel: .cancel
        }
        try await resolveDecision(decisionID: id, action: action)
    }

    public func goatBotResumeQueue(botID: String, chatID: String) async throws {
        let target = try confirmedBotTarget(botID, thread: chatID)
        let host = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID, message: BotL10n.sendQueuedDenied(GoatL10n.activeLocale)
        )
        var params: [String: Any] = ["threadId": chatID]
        if let machine = target.remoteMachine?.wireObject { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: host, method: "resume_queue",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString
        )
        notifyThreadChanged(environmentID: host, rawThreadID: chatID)
    }

    // MARK: - Proactive draft replies

    public func goatBotBriefingDrafts(botID: String, briefingID: String) async throws -> [String: GoatBotProactiveDraft] {
        let result = try await proactiveDraftAction(botID: botID, ["action": "list_briefings", "limit": 10])
        let drafts = Dictionary(
            ((result["drafts"] as? [[String: Any]]) ?? []).compactMap(GoatBotProactiveDraft.init(wire:)).map { ($0.id, $0) },
            uniquingKeysWith: { first, _ in first }
        )
        let briefing = ((result["briefings"] as? [[String: Any]]) ?? []).first { $0["id"] as? String == briefingID }
        var byCause: [String: GoatBotProactiveDraft] = [:]
        for item in (briefing?["items"] as? [[String: Any]]) ?? [] {
            guard let cause = LiveGoatCoreClientBotSettingsStore.nonEmpty(item["causeKey"]),
                  let draftID = LiveGoatCoreClientBotSettingsStore.nonEmpty(item["draftId"]) else { continue }
            byCause[cause] = drafts[draftID] ?? GoatBotProactiveDraft(id: draftID)
        }
        return byCause
    }

    public func goatBotPrepareDraft(botID: String, draftID: String) async throws -> GoatBotDraftChallenge {
        let result = try await proactiveDraftAction(botID: botID, ["action": "prepare_draft_send", "draftId": draftID], sends: true)
        guard let challenge = GoatBotDraftChallenge(wire: result["draftChallenge"]), challenge.draftID == draftID else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a draft approval challenge.")
        }
        return challenge
    }

    public func goatBotSendDraft(botID: String, challenge: GoatBotDraftChallenge, text: String) async throws {
        let approved = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !approved.isEmpty else { throw GoatCoreError.rpcFailure(message: "Reply message cannot be empty.") }
        var action: [String: Any] = [
            "action": "send_draft",
            "draftId": challenge.draftID,
            "approvalNonce": challenge.nonce,
            "expectedChannelId": challenge.channelID,
            "text": approved,
            "approvedTextSha256": SHA256.hash(data: Data(approved.utf8)).map { String(format: "%02x", $0) }.joined(),
        ]
        if let threadTS = challenge.threadTS { action["expectedThreadTs"] = threadTS }
        _ = try await proactiveDraftAction(botID: botID, action, sends: true)
    }

    public func goatBotDiscardDraft(botID: String, draftID: String) async throws {
        _ = try await proactiveDraftAction(botID: botID, ["action": "discard_draft", "draftId": draftID])
    }

    /// The host admits preparing and sending a draft only with `settings:write` (`phone_policy.rs`). It answers after the
    /// message went out, so sending waits as long as the RN app does.
    private func proactiveDraftAction(botID: String, _ action: [String: Any], sends: Bool = false) async throws -> [String: Any] {
        let target = try confirmedBotTarget(botID)
        let refusal = "Permission required to answer proactive drafts."
        let host = sends
            ? try requireWritableBotSettingsEnvironment(target.transportEnvironmentID, message: refusal)
            : try requireOperableBotSettingsEnvironment(target.transportEnvironmentID, message: refusal)
        let raw = try await performCanonicalRPC(
            environmentID: host, method: "proactive_action",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["action": action]), clientRequestID: UUID().uuidString,
            timeoutMs: sends ? 30_000 : Self.defaultRpcTimeoutMs
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return (root["proactive"] as? [String: Any]) ?? root
    }

    // MARK: - Member editor

    /// Only the bot's own computer takes a profile edit. The Hub relay admits a model change alone (`phone_roster.rs`).
    private func editableMember(_ botID: String) throws -> ConfirmedBotTarget {
        let target = try confirmedBotTarget(botID)
        guard target.remoteMachine == nil else {
            throw GoatCoreError.rpcFailure(message: "Pair this phone with the bot's computer to edit it.")
        }
        _ = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID, message: "Permission required to save bot profile."
        )
        return target
    }

    public func goatBotMemberSource(botID: String) async throws -> GoatBotMemberEditorSource {
        let target = try editableMember(botID)
        return GoatBotMemberEditorSource(
            profile: GoatBotMemberProfile(wire: target.profile),
            environmentID: target.botEnvironmentID,
            machines: parityMachines(environmentID: target.transportEnvironmentID),
            canChooseMachine: frames.botSettings.botWork.keepsWorkMachines(environmentID: target.transportEnvironmentID),
            canSetFastReplies: frames.botSettings.botWork.keepsFastReplies(environmentID: target.transportEnvironmentID)
        )
    }

    public func goatBotSaveMember(botID: String, from saved: GoatBotMemberProfile, to edited: GoatBotMemberProfile) async throws {
        let target = try editableMember(botID)
        var params = edited.changes(from: saved)
        if edited.fastReplies != saved.fastReplies {
            // From the profile as it is now, so a fast model picked elsewhere since the editor opened stays.
            params["fastRouting"] = Self.fastRouting(target.profile["fastRouting"], isOn: edited.fastReplies)
        }
        guard !params.isEmpty else { return }
        guard (params["name"] as? String)?.isEmpty != true else {
            throw GoatCoreError.rpcFailure(message: "Bot name cannot be empty.")
        }
        params["botId"] = target.rawBotID
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString
        )
        applyUpdatedBotProfile(fromRawJSON: raw, target: target)
    }

    public func goatBotUploadMemberPhoto(botID: String, data: Data, mimeType: String) async throws -> String {
        let target = try editableMember(botID)
        return try await uploadSettingsBotAvatar(environmentID: target.transportEnvironmentID, data: data, mimeType: mimeType)
    }
}

// MARK: - Forwarding through CutoverGatedGoatCoreClient and DeferredLiveGoatCoreClient

protocol MobileBotParityForwarding: GoatCoreClientProtocol, GoatBotParityClientProtocol {}
extension CutoverGatedGoatCoreClient: MobileBotParityForwarding {}
extension DeferredLiveGoatCoreClient: MobileBotParityForwarding {}

extension MobileBotParityForwarding {
    public func goatBotParityUpdates(botID: String, chatID: String) -> AsyncStream<GoatBotParityState> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task {
                if let live = try? await mobileLiveClient(self) {
                    for await state in live.goatBotParityUpdates(botID: botID, chatID: chatID) { continuation.yield(state) }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func goatBotSetPoolPrimary(botID: String, nodeID: String?) async throws -> String? {
        try await mobileLiveClient(self).goatBotSetPoolPrimary(botID: botID, nodeID: nodeID)
    }

    public func goatBotMoveHome(environmentID: String) async throws {
        try await mobileLiveClient(self).goatBotMoveHome(environmentID: environmentID)
    }

    public func goatBotRespondToChildApproval(id: String, decision: GoatBotApprovalDecision) async throws {
        try await mobileLiveClient(self).goatBotRespondToChildApproval(id: id, decision: decision)
    }

    public func goatBotResumeQueue(botID: String, chatID: String) async throws {
        try await mobileLiveClient(self).goatBotResumeQueue(botID: botID, chatID: chatID)
    }

    public func goatBotBriefingDrafts(botID: String, briefingID: String) async throws -> [String: GoatBotProactiveDraft] {
        try await mobileLiveClient(self).goatBotBriefingDrafts(botID: botID, briefingID: briefingID)
    }

    public func goatBotPrepareDraft(botID: String, draftID: String) async throws -> GoatBotDraftChallenge {
        try await mobileLiveClient(self).goatBotPrepareDraft(botID: botID, draftID: draftID)
    }

    public func goatBotSendDraft(botID: String, challenge: GoatBotDraftChallenge, text: String) async throws {
        try await mobileLiveClient(self).goatBotSendDraft(botID: botID, challenge: challenge, text: text)
    }

    public func goatBotDiscardDraft(botID: String, draftID: String) async throws {
        try await mobileLiveClient(self).goatBotDiscardDraft(botID: botID, draftID: draftID)
    }

    public func goatBotMemberSource(botID: String) async throws -> GoatBotMemberEditorSource {
        try await mobileLiveClient(self).goatBotMemberSource(botID: botID)
    }

    public func goatBotSaveMember(botID: String, from saved: GoatBotMemberProfile, to edited: GoatBotMemberProfile) async throws {
        try await mobileLiveClient(self).goatBotSaveMember(botID: botID, from: saved, to: edited)
    }

    public func goatBotUploadMemberPhoto(botID: String, data: Data, mimeType: String) async throws -> String {
        try await mobileLiveClient(self).goatBotUploadMemberPhoto(botID: botID, data: data, mimeType: mimeType)
    }
}
