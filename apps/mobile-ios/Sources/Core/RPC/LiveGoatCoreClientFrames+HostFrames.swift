import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - U-P1-5 Live HostFrame Notifications

extension Notification.Name {
    public static let goatLiveThreadUsageDidChange = Notification.Name("si.goat.native.liveThreadUsageDidChange")
    public static let goatLiveThreadGroupsDidChange = Notification.Name("si.goat.native.liveThreadGroupsDidChange")
    public static let goatLiveAttentionDidChange = Notification.Name("si.goat.native.liveAttentionDidChange")
    public static let goatLiveHistoryBackfillDidArrive = Notification.Name("si.goat.native.liveHistoryBackfillDidArrive")
    public static let goatLiveAgentCursorDidChange = Notification.Name("si.goat.native.liveAgentCursorDidChange")
    public static let goatLiveAppearanceDidChange = Notification.Name("si.goat.native.liveAppearanceDidChange")
    public static let goatLiveKeybindingsDidChange = Notification.Name("si.goat.native.liveKeybindingsDidChange")
    public static let goatLiveSignInDidChange = Notification.Name("si.goat.native.liveSignInDidChange")
    public static let goatLiveViewRemoteDidChange = Notification.Name("si.goat.native.liveViewRemoteDidChange")
    public static let goatLiveStorageCleanupDidChange = Notification.Name("si.goat.native.liveStorageCleanupDidChange")
}

// MARK: - Exhaustive 85-HostFrame Discriminants (R-19C Parity)

public enum HostFrameDomain: String, Sendable, Equatable, CaseIterable {
    case projects, threadGroups = "thread_groups", providers, inbox, attention, settings, cards, handshake
    case threadStream = "thread_stream", threadLifecycle = "thread_lifecycle", threadMeta = "thread_meta"
    case browserOverlay = "browser_overlay", history, projectClones = "project_clones"
    case storageCleanup = "storage_cleanup", artifacts, fleet, fleetUsage = "fleet_usage", memory, usage
    case hostStatus = "host_status", phones, notifications, vcs, checkpoints, protocolFrame = "protocol"
    case bots, proactive, terminal, workspace, screenRelay = "screen_relay", pullRequests = "pull_requests"
    case computerUse = "computer_use", clientPreferences = "client_preferences", liveView = "live_view", board
}

/// Exhaustive 85-variant `HostFrame` route discriminant (`crates/goat2-client-core/src/ingest/types.rs`).
public enum HostFrameRouteKind: String, Sendable, Equatable, CaseIterable {
    case projects = "projects", threadGroups = "thread_groups", providers = "providers", inbox = "inbox"
    case attention = "attention", settings = "settings", cardsReset = "cards_reset", cardChanged = "card_changed"
    case cardPage = "card_page", cardsChanged = "cards_changed", cardRemoved = "card_removed"
    case cardsCaughtUp = "cards_caught_up", meshHello = "mesh_hello", phoneHello = "phone_hello"
    case threadReset = "thread_reset", threadEvent = "thread_event", threadEventBatch = "thread_event_batch"
    case threadUsage = "thread_usage", promptSuggestion = "prompt_suggestion", threadCaughtUp = "thread_caught_up"
    case browserTabOwner = "browser_tab_owner", browserTabOwnersCaughtUp = "browser_tab_owners_caught_up"
    case agentCursor = "agent_cursor", itemStarted = "item_started", textAppend = "text_append", page = "page"
    case threadFindMatches = "thread_find_matches", historyBackfill = "history_backfill"
    case projectClones = "project_clones", storageCleanupReport = "storage_cleanup_report"
    case storageCleanupRun = "storage_cleanup_run", artifactUpdated = "artifact_updated", fleet = "fleet"
    case fleetSummary = "fleet_summary", fleetDelta = "fleet_delta", fleetUsage = "fleet_usage"
    case fleetUsageDelta = "fleet_usage_delta", memoryStatus = "memory_status", usage = "usage"
    case hostStatus = "host_status", phones = "phones", phonePairing = "phone_pairing"
    case phonePairingEnded = "phone_pairing_ended", phoneInviteEnded = "phone_invite_ended"
    case notificationDismissed = "notification_dismissed"
    case temporaryWebSessionAlert = "temporary_web_session_alert", phoneAlert = "phone_alert"
    case vcsCommits = "vcs_commits", vcsDiff = "vcs_diff", vcsPatch = "vcs_patch"
    case vcsDiffFileContents = "vcs_diff_file_contents", checkpointRestore = "checkpoint_restore"
    case checkpointRedo = "checkpoint_redo", gitActionProgress = "git_action_progress"
    case error = "error", ping = "ping", commandResult = "command_result"
    case botChanged = "bot_changed", botRemoved = "bot_removed", botWorkChanged = "bot_work_changed"
    case proactiveChanged = "proactive_changed", terminalOutput = "terminal_output"
    case terminalExited = "terminal_exited", terminalResized = "terminal_resized"
    case terminalStatus = "terminal_status", terminalResume = "terminal_resume"
    case workspaceWatching = "workspace_watching", workspaceChanged = "workspace_changed"
    case screenTabRequest = "screen_tab_request", screenBrowserPolicy = "screen_browser_policy"
    case screenTabCancel = "screen_tab_cancel", showPermissionGuide = "show_permission_guide"
    case closePermissionGuide = "close_permission_guide", pullRequestChanged = "pull_request_changed"
    case vcsStatusChanged = "vcs_status_changed", vcsBranchChanged = "vcs_branch_changed"
    case pullRequestRefreshes = "pull_request_refreshes", computerUseState = "computer_use_state"
    case appearanceUpdated = "appearance_updated", keybindingsUpdated = "keybindings_updated"
    case signInChanged = "sign_in_changed", previewFrame = "preview_frame"
    case liveViewControlChanged = "live_view_control_changed"
    case liveViewRemoteChanged = "live_view_remote_changed", boardUpdate = "board_update"

    public var domain: HostFrameDomain {
        switch self {
        case .projects: .projects
        case .threadGroups: .threadGroups
        case .providers: .providers
        case .inbox: .inbox
        case .attention: .attention
        case .settings: .settings
        case .cardsReset, .cardChanged, .cardPage, .cardsChanged, .cardRemoved, .cardsCaughtUp: .cards
        case .meshHello, .phoneHello: .handshake
        case .itemStarted, .textAppend: .threadStream
        case .threadReset, .threadEvent, .threadEventBatch, .threadCaughtUp: .threadLifecycle
        case .threadUsage, .promptSuggestion, .threadFindMatches: .threadMeta
        case .browserTabOwner, .browserTabOwnersCaughtUp, .agentCursor: .browserOverlay
        case .page, .historyBackfill: .history
        case .projectClones: .projectClones
        case .storageCleanupReport, .storageCleanupRun: .storageCleanup
        case .artifactUpdated: .artifacts
        case .fleet, .fleetSummary, .fleetDelta: .fleet
        case .fleetUsage, .fleetUsageDelta: .fleetUsage
        case .memoryStatus: .memory
        case .usage: .usage
        case .hostStatus: .hostStatus
        case .phones, .phonePairing, .phonePairingEnded, .phoneInviteEnded: .phones
        case .notificationDismissed, .temporaryWebSessionAlert, .phoneAlert: .notifications
        case .vcsCommits, .vcsDiff, .vcsPatch, .vcsDiffFileContents, .gitActionProgress, .vcsStatusChanged, .vcsBranchChanged: .vcs
        case .checkpointRestore, .checkpointRedo: .checkpoints
        case .error, .ping, .commandResult: .protocolFrame
        case .botChanged, .botRemoved, .botWorkChanged: .bots
        case .proactiveChanged: .proactive
        case .terminalOutput, .terminalExited, .terminalResized, .terminalStatus, .terminalResume: .terminal
        case .workspaceWatching, .workspaceChanged: .workspace
        case .screenTabRequest, .screenBrowserPolicy, .screenTabCancel, .showPermissionGuide, .closePermissionGuide: .screenRelay
        case .pullRequestChanged, .pullRequestRefreshes: .pullRequests
        case .computerUseState: .computerUse
        case .appearanceUpdated, .keybindingsUpdated, .signInChanged: .clientPreferences
        case .previewFrame, .liveViewControlChanged, .liveViewRemoteChanged: .liveView
        case .boardUpdate: .board
        }
    }
}

public struct NormalizedHostFrameEvent: Sendable, Equatable {
    public let environmentID: String, socketID: String
    public let kind: HostFrameRouteKind, domain: HostFrameDomain, wireType: String
    public let subID: String?, reqID: String?, machineNodeID: String?, machineName: String?
    public let threadID: String?, itemID: String?, botID: String?, boardID: String?
    public let terminalID: String?, cwd: String?, sequence: UInt64?, epoch: String?
    public let ok: Bool?, count: UInt32?, errorCode: String?, errorMessage: String?
    public let hasReplayGap: Bool, requiresResync: Bool, rawJSON: String
}

// MARK: - Typed U-P1-5 Live HostFrame Events

public struct HostThreadUsageEvent: Sendable, Equatable {
    public let environmentID: String, targetEnvironmentID: String, threadID: String, subID: String?
    public let inputTokens: UInt64?, outputTokens: UInt64?, cachedInputTokens: UInt64?
    public let totalTokens: UInt64?, contextWindowTokens: UInt64?, costUsd: Double?, rawJSON: String
}

public struct HostThreadGroupsEvent: Sendable, Equatable {
    public let environmentID: String, subID: String?, groupCount: Int, hasMore: Bool, rawJSON: String
}

public struct HostAttentionEvent: Sendable, Equatable {
    public let environmentID: String, subID: String?, eventCount: Int, hasGap: Bool, rawJSON: String
}

public struct HostHistoryBackfillEvent: Sendable, Equatable {
    public let environmentID: String, targetEnvironmentID: String, reqID: String?, threadID: String
    public let lineCount: Int, hasMore: Bool, nextBeforeSeq: UInt64?, rawJSON: String
}

public struct HostAgentCursorEvent: Sendable, Equatable {
    public let environmentID: String, targetEnvironmentID: String, subID: String?, threadID: String
    public let active: Bool, x: Double?, y: Double?, label: String?, rawJSON: String
}

public struct HostAppearanceUpdatedEvent: Sendable, Equatable {
    public let environmentID: String, theme: String?, mode: String?, rawJSON: String
}

public struct HostKeybindingsUpdatedEvent: Sendable, Equatable {
    public let environmentID: String, ruleCount: Int, rawJSON: String
}

public struct HostSignInChangedEvent: Sendable, Equatable {
    public let environmentID: String, signedIn: Bool?, accountID: String?, rawJSON: String
}

public struct HostLiveViewRemoteChangedEvent: Sendable, Equatable {
    public let environmentID: String, targetEnvironmentID: String, active: Bool?, rawJSON: String
}

public struct HostStorageCleanupEvent: Sendable, Equatable {
    public let environmentID: String, subID: String?, isRun: Bool, hasReport: Bool, status: String?, rawJSON: String
}

// MARK: - Canonical R-19C HostFrame Router

public enum HostFrameRouter {
    public static func knownWireTypes() -> [String] {
        #if canImport(GoatClientCore)
        return GoatClientCore.knownHostFrameWireTypes()
        #else
        return HostFrameRouteKind.allCases.map(\.rawValue)
        #endif
    }

    public static func routeStrict(
        rawJSON: String,
        environmentID: String = "",
        socketID: String = ""
    ) throws -> NormalizedHostFrameEvent {
        #if canImport(GoatClientCore)
        let ffi = try GoatClientCore.routeHostFrameJson(rawJson: rawJSON)
        return fromFfi(ffi, environmentID: environmentID, socketID: socketID)
        #else
        let trimmed = rawJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw GoatCoreError.rpcFailure(message: "host frame JSON input is empty") }
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(trimmed) else {
            throw GoatCoreError.rpcFailure(message: "host frame is not valid JSON")
        }
        guard let wireType = root["type"] as? String, let kind = HostFrameRouteKind(rawValue: wireType) else {
            throw GoatCoreError.rpcFailure(message: "unknown or missing HostFrame type")
        }
        return normalize(kind: kind, root: root, rawJSON: rawJSON, environmentID: environmentID, socketID: socketID)
        #endif
    }

    public static func route(
        rawJSON: String,
        preParsedRoot: [String: Any]? = nil,
        environmentID: String = "",
        socketID: String = ""
    ) -> NormalizedHostFrameEvent? {
        #if canImport(GoatClientCore)
        if let ffi = try? GoatClientCore.routeHostFrameJson(rawJson: rawJSON) {
            return fromFfi(ffi, environmentID: environmentID, socketID: socketID)
        }
        guard let root = preParsedRoot ?? LiveGoatCoreClientProjections.parseJSONObject(rawJSON),
              let wireType = root["type"] as? String, let kind = HostFrameRouteKind(rawValue: wireType) else { return nil }
        return normalize(kind: kind, root: root, rawJSON: rawJSON, environmentID: environmentID, socketID: socketID)
        #else
        guard let root = preParsedRoot ?? LiveGoatCoreClientProjections.parseJSONObject(rawJSON),
              let wireType = root["type"] as? String, let kind = HostFrameRouteKind(rawValue: wireType) else { return nil }
        return normalize(kind: kind, root: root, rawJSON: rawJSON, environmentID: environmentID, socketID: socketID)
        #endif
    }

    private static func normalize(
        kind: HostFrameRouteKind,
        root: [String: Any],
        rawJSON: String,
        environmentID: String,
        socketID: String
    ) -> NormalizedHostFrameEvent {
        let machine = root["machine"] as? [String: Any]
        let card = root["card"] as? [String: Any]
        let cardMachine = card?["machine"] as? [String: Any]
        let cursor = root["cursor"] as? [String: Any]
        let item = root["item"] as? [String: Any]
        let bot = root["bot"] as? [String: Any]
        let line = root["line"] as? [String: Any]
        let str: (Any?) -> String? = { ($0 as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue }
        let u64: (Any?) -> UInt64? = LiveGoatCoreClientProjections.uint64Value

        var count: UInt32?
        if kind == .fleetDelta || kind == .fleetUsageDelta {
            let upd = (root["updated"] as? [Any])?.count ?? 0
            let rem = (root["removed"] as? [Any])?.count ?? 0
            count = UInt32(clamping: upd + rem)
        } else if kind == .cardChanged || kind == .threadEvent {
            count = 1
        } else if kind == .notificationDismissed {
            let badge = u64(root["badgeCount"]) ?? u64(root["threadOpenAsks"])
            count = badge.map { UInt32(clamping: $0) }
        } else {
            for key in ["projects", "groups", "providers", "items", "events", "cards", "pages", "lines", "clones", "machines", "phones", "rows", "directories", "rules"] {
                if let arr = root[key] as? [Any] { count = UInt32(clamping: arr.count); break }
            }
            if count == nil, let total = u64(root["total"]) { count = UInt32(clamping: total) }
        }

        let hasGap = (root["replayGap"] != nil && !(root["replayGap"] is NSNull))
            || (root["gap"] != nil && !(root["gap"] is NSNull))
        let updateObj = root["update"] as? [String: Any]
        let boardResync = kind == .boardUpdate && ((updateObj?["kind"] as? String) == "resync" || (updateObj?["type"] as? String) == "resync")
        let requiresResync = kind == .cardsReset || kind == .threadReset || (kind == .attention && hasGap) || boardResync
            || (root["overflow"] as? Bool == true) || (root["reset"] as? Bool == true)

        var ok: Bool?
        for key in ["ok", "hasMore", "delta", "live", "resumed", "isRepo", "replace"] {
            if let flag = root[key] as? Bool { ok = flag; break }
        }
        if ok == nil {
            if kind == .promptSuggestion { ok = (root["suggestion"] != nil && !(root["suggestion"] is NSNull)) }
            else if kind == .storageCleanupReport { ok = (root["report"] != nil && !(root["report"] is NSNull)) }
            else if kind == .browserTabOwner, let closed = root["closed"] as? Bool { ok = !closed }
            else if kind == .artifactUpdated, let deleted = root["deleted"] as? Bool { ok = !deleted }
            else if kind == .computerUseState, let stopped = root["emergencyStopped"] as? Bool { ok = !stopped }
            else if kind == .error { ok = false }
        }

        let seqCandidates: [Any?] = [
            root["sequence"], root["seq"], root["cardSeq"], card?["cardSeq"], line?["seq"],
            cursor?["seq"], cursor?["cardSeq"], cursor?["position"], root["offset"], root["nextBeforeSeq"], root["revision"],
        ]
        var sequence: UInt64?
        for raw in seqCandidates { if let val = u64(raw) { sequence = val; break } }

        let errObj = root["error"] as? [String: Any]
        let errorCode = str(root["code"]) ?? str(errObj?["code"])
        let errorMessage = str(root["message"]) ?? str(errObj?["message"])
        let machineNodeID = str(machine?["nodeId"]) ?? str(cardMachine?["nodeId"]) ?? str(root["nodeId"]) ?? str(root["environmentId"]) ?? str(root["homeNodeId"])
        let machineName = str(machine?["name"]) ?? str(cardMachine?["name"]) ?? str(root["label"])
        let epoch = str(root["epoch"]) ?? str(cursor?["epoch"]) ?? str(root["ownerEpoch"]) ?? u64(root["epoch"]).map(String.init)
        return NormalizedHostFrameEvent(
            environmentID: environmentID, socketID: socketID, kind: kind, domain: kind.domain, wireType: kind.rawValue,
            subID: str(root["subId"]), reqID: str(root["reqId"]) ?? str(root["id"]),
            machineNodeID: machineNodeID, machineName: machineName,
            threadID: str(root["threadId"]) ?? str(card?["id"]),
            itemID: str(root["itemId"]) ?? str(item?["id"]),
            botID: str(root["botId"]) ?? str(bot?["botId"]),
            boardID: str(root["boardId"]),
            terminalID: str(root["terminalId"]),
            cwd: str(root["cwd"]) ?? (root["directories"] as? [String])?.first,
            sequence: sequence, epoch: epoch,
            ok: ok, count: count, errorCode: errorCode, errorMessage: errorMessage,
            hasReplayGap: kind == .threadCaughtUp && hasGap, requiresResync: requiresResync, rawJSON: rawJSON
        )
    }

    #if canImport(GoatClientCore)
    private static func fromFfi(_ f: FfiNormalizedHostFrame, environmentID: String, socketID: String) -> NormalizedHostFrameEvent {
        NormalizedHostFrameEvent(
            environmentID: environmentID, socketID: socketID, kind: mapFfiKind(f.kind), domain: mapFfiDomain(f.domain),
            wireType: f.wireType, subID: f.subId, reqID: f.reqId, machineNodeID: f.machineNodeId, machineName: f.machineName,
            threadID: f.threadId, itemID: f.itemId, botID: f.botId, boardID: f.boardId, terminalID: f.terminalId, cwd: f.cwd,
            sequence: f.sequence, epoch: f.epoch, ok: f.ok, count: f.count, errorCode: f.errorCode, errorMessage: f.errorMessage,
            hasReplayGap: f.hasReplayGap, requiresResync: f.requiresResync, rawJSON: f.rawJson
        )
    }

    private static func mapFfiDomain(_ d: FfiHostFrameDomain) -> HostFrameDomain {
        switch d {
        case .projects: .projects; case .threadGroups: .threadGroups; case .providers: .providers; case .inbox: .inbox
        case .attention: .attention; case .settings: .settings; case .cards: .cards; case .handshake: .handshake
        case .threadStream: .threadStream; case .threadLifecycle: .threadLifecycle; case .threadMeta: .threadMeta
        case .browserOverlay: .browserOverlay; case .history: .history; case .projectClones: .projectClones
        case .storageCleanup: .storageCleanup; case .artifacts: .artifacts; case .fleet: .fleet; case .fleetUsage: .fleetUsage
        case .memory: .memory; case .usage: .usage; case .hostStatus: .hostStatus; case .phones: .phones
        case .notifications: .notifications; case .vcs: .vcs; case .checkpoints: .checkpoints; case .`protocol`: .protocolFrame
        case .bots: .bots; case .proactive: .proactive; case .terminal: .terminal; case .workspace: .workspace
        case .screenRelay: .screenRelay; case .pullRequests: .pullRequests; case .computerUse: .computerUse
        case .clientPreferences: .clientPreferences; case .liveView: .liveView; case .board: .board
        }
    }

    private static func mapFfiKind(_ k: FfiHostFrameRouteKind) -> HostFrameRouteKind {
        switch k {
        case .projects: .projects; case .threadGroups: .threadGroups; case .providers: .providers; case .inbox: .inbox
        case .attention: .attention; case .settings: .settings; case .cardsReset: .cardsReset; case .cardChanged: .cardChanged
        case .cardPage: .cardPage; case .cardsChanged: .cardsChanged; case .cardRemoved: .cardRemoved
        case .cardsCaughtUp: .cardsCaughtUp; case .meshHello: .meshHello; case .phoneHello: .phoneHello
        case .threadReset: .threadReset; case .threadEvent: .threadEvent; case .threadEventBatch: .threadEventBatch
        case .threadUsage: .threadUsage; case .promptSuggestion: .promptSuggestion; case .threadCaughtUp: .threadCaughtUp
        case .browserTabOwner: .browserTabOwner; case .browserTabOwnersCaughtUp: .browserTabOwnersCaughtUp
        case .agentCursor: .agentCursor; case .itemStarted: .itemStarted; case .textAppend: .textAppend; case .page: .page
        case .threadFindMatches: .threadFindMatches; case .historyBackfill: .historyBackfill
        case .projectClones: .projectClones; case .storageCleanupReport: .storageCleanupReport
        case .storageCleanupRun: .storageCleanupRun; case .artifactUpdated: .artifactUpdated; case .fleet: .fleet
        case .fleetSummary: .fleetSummary; case .fleetDelta: .fleetDelta; case .fleetUsage: .fleetUsage
        case .fleetUsageDelta: .fleetUsageDelta; case .memoryStatus: .memoryStatus; case .usage: .usage
        case .hostStatus: .hostStatus; case .phones: .phones; case .phonePairing: .phonePairing
        case .phonePairingEnded: .phonePairingEnded; case .phoneInviteEnded: .phoneInviteEnded
        case .notificationDismissed: .notificationDismissed
        case .temporaryWebSessionAlert: .temporaryWebSessionAlert; case .phoneAlert: .phoneAlert
        case .vcsCommits: .vcsCommits; case .vcsDiff: .vcsDiff; case .vcsPatch: .vcsPatch
        case .vcsDiffFileContents: .vcsDiffFileContents; case .checkpointRestore: .checkpointRestore
        case .checkpointRedo: .checkpointRedo; case .gitActionProgress: .gitActionProgress
        case .error: .error; case .ping: .ping; case .commandResult: .commandResult
        case .botChanged: .botChanged; case .botRemoved: .botRemoved; case .botWorkChanged: .botWorkChanged
        case .proactiveChanged: .proactiveChanged; case .terminalOutput: .terminalOutput
        case .terminalExited: .terminalExited; case .terminalResized: .terminalResized
        case .terminalStatus: .terminalStatus; case .terminalResume: .terminalResume
        case .workspaceWatching: .workspaceWatching; case .workspaceChanged: .workspaceChanged
        case .screenTabRequest: .screenTabRequest; case .screenBrowserPolicy: .screenBrowserPolicy
        case .screenTabCancel: .screenTabCancel; case .showPermissionGuide: .showPermissionGuide
        case .closePermissionGuide: .closePermissionGuide; case .pullRequestChanged: .pullRequestChanged
        case .vcsStatusChanged: .vcsStatusChanged; case .vcsBranchChanged: .vcsBranchChanged
        case .pullRequestRefreshes: .pullRequestRefreshes; case .computerUseState: .computerUseState
        case .appearanceUpdated: .appearanceUpdated; case .keybindingsUpdated: .keybindingsUpdated
        case .signInChanged: .signInChanged; case .previewFrame: .previewFrame
        case .liveViewControlChanged: .liveViewControlChanged
        case .liveViewRemoteChanged: .liveViewRemoteChanged; case .boardUpdate: .boardUpdate
        }
    }
    #endif
}

// MARK: - U-P1-5 Live HostFrame State & Typed Dispatch on LiveGoatCoreClientFrames

extension LiveGoatCoreClientFrames {
    private static let maxTrackedPerEnvLiveEvents = 256

    func latestThreadUsage(environmentID: String, threadID: String) -> HostThreadUsageEvent? {
        lock.withLock { threadUsageByEnvAndThread[environmentID]?[threadID] }
    }

    func latestThreadGroups(environmentID: String) -> HostThreadGroupsEvent? {
        lock.withLock { threadGroupsByEnv[environmentID] }
    }

    func latestAttention(environmentID: String) -> HostAttentionEvent? {
        lock.withLock { attentionByEnv[environmentID] }
    }

    func latestAgentCursor(environmentID: String, threadID: String) -> HostAgentCursorEvent? {
        lock.withLock { agentCursorByEnvAndThread[environmentID]?[threadID] }
    }

    func latestAppearance(environmentID: String) -> HostAppearanceUpdatedEvent? {
        lock.withLock { appearanceByEnv[environmentID] }
    }

    func latestStorageCleanup(environmentID: String) -> HostStorageCleanupEvent? {
        lock.withLock { storageCleanupByEnv[environmentID] }
    }

    func dispatchExtendedLiveHostFrame(
        routed: NormalizedHostFrameEvent,
        root: [String: Any],
        environmentID: String
    ) {
        let u64 = LiveGoatCoreClientProjections.uint64Value
        let dbl: (Any?) -> Double? = { ($0 as? Double) ?? ($0 as? NSNumber)?.doubleValue }
        let str: (Any?) -> String? = { ($0 as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue }
        let resolvedEnv: String = {
            if let remote = routed.machineNodeID, MobileWireRoutingBridge.isValidHostEnvironmentID(remote) { return remote }
            return environmentID
        }()

        switch routed.kind {
        case .threadUsage:
            guard let threadID = routed.threadID ?? str(root["threadId"]) else { return }
            let u = (root["usage"] as? [String: Any]) ?? root
            let event = HostThreadUsageEvent(
                environmentID: environmentID, targetEnvironmentID: resolvedEnv, threadID: threadID, subID: routed.subID,
                inputTokens: u64(u["inputTokens"]) ?? u64(u["input_tokens"]),
                outputTokens: u64(u["outputTokens"]) ?? u64(u["output_tokens"]),
                cachedInputTokens: u64(u["cachedInputTokens"]) ?? u64(u["cached_input_tokens"]),
                totalTokens: u64(u["totalTokens"]) ?? u64(u["total_tokens"]),
                contextWindowTokens: u64(u["contextWindowTokens"]) ?? u64(u["context_window_tokens"]),
                costUsd: dbl(u["costUsd"]) ?? dbl(u["cost_usd"]), rawJSON: routed.rawJSON
            )
            lock.withLock {
                var map = threadUsageByEnvAndThread[resolvedEnv] ?? [:]
                if map.count >= Self.maxTrackedPerEnvLiveEvents, map[threadID] == nil { map.removeAll(keepingCapacity: true) }
                map[threadID] = event
                threadUsageByEnvAndThread[resolvedEnv] = map
            }
            onThreadUsageUpdated?(event)
            NotificationCenter.default.post(name: .goatLiveThreadUsageDidChange, object: nil, userInfo: ["event": event])

        case .threadGroups:
            let count = routed.count.map(Int.init) ?? (root["groups"] as? [Any])?.count ?? 0
            let event = HostThreadGroupsEvent(
                environmentID: environmentID, subID: routed.subID, groupCount: count,
                hasMore: routed.ok ?? (root["hasMore"] as? Bool) ?? false, rawJSON: routed.rawJSON
            )
            lock.withLock { threadGroupsByEnv[environmentID] = event }
            onThreadGroupsUpdated?(event)
            NotificationCenter.default.post(name: .goatLiveThreadGroupsDidChange, object: nil, userInfo: ["event": event])

        case .attention:
            let count = routed.count.map(Int.init) ?? (root["events"] as? [Any])?.count ?? 0
            let hasGap = routed.requiresResync || (root["gap"] != nil && !(root["gap"] is NSNull))
            let event = HostAttentionEvent(
                environmentID: environmentID, subID: routed.subID, eventCount: count, hasGap: hasGap, rawJSON: routed.rawJSON
            )
            lock.withLock { attentionByEnv[environmentID] = event }
            onAttentionUpdated?(event)
            NotificationCenter.default.post(name: .goatLiveAttentionDidChange, object: nil, userInfo: ["event": event])

        case .historyBackfill:
            guard let threadID = routed.threadID ?? str(root["threadId"]) else { return }
            let count = routed.count.map(Int.init) ?? (root["lines"] as? [Any])?.count ?? 0
            let event = HostHistoryBackfillEvent(
                environmentID: environmentID, targetEnvironmentID: resolvedEnv, reqID: routed.reqID, threadID: threadID,
                lineCount: count, hasMore: routed.ok ?? (root["hasMore"] as? Bool) ?? false,
                nextBeforeSeq: routed.sequence ?? u64(root["nextBeforeSeq"]), rawJSON: routed.rawJSON
            )
            onHistoryBackfillReceived?(event)
            NotificationCenter.default.post(name: .goatLiveHistoryBackfillDidArrive, object: nil, userInfo: ["event": event])

        case .agentCursor:
            guard let threadID = routed.threadID ?? str(root["threadId"]) else { return }
            let cursorObj = (root["cursor"] as? [String: Any]) ?? root
            let event = HostAgentCursorEvent(
                environmentID: environmentID, targetEnvironmentID: resolvedEnv, subID: routed.subID, threadID: threadID,
                active: (cursorObj["active"] as? Bool) ?? (root["active"] as? Bool) ?? true,
                x: dbl(cursorObj["x"]), y: dbl(cursorObj["y"]),
                label: str(cursorObj["label"]) ?? str(root["label"]), rawJSON: routed.rawJSON
            )
            lock.withLock {
                var map = agentCursorByEnvAndThread[resolvedEnv] ?? [:]
                if map.count >= Self.maxTrackedPerEnvLiveEvents, map[threadID] == nil { map.removeAll(keepingCapacity: true) }
                map[threadID] = event
                agentCursorByEnvAndThread[resolvedEnv] = map
            }
            onAgentCursorUpdated?(event)
            NotificationCenter.default.post(name: .goatLiveAgentCursorDidChange, object: nil, userInfo: ["event": event])

        case .appearanceUpdated:
            let app = (root["appearance"] as? [String: Any]) ?? root
            let event = HostAppearanceUpdatedEvent(
                environmentID: environmentID, theme: str(app["theme"]) ?? str(app["preset"]),
                mode: str(app["mode"]) ?? str(app["colorScheme"]), rawJSON: routed.rawJSON
            )
            lock.withLock { appearanceByEnv[environmentID] = event }
            onAppearanceUpdated?(event)
            NotificationCenter.default.post(name: .goatLiveAppearanceDidChange, object: nil, userInfo: ["event": event])

        case .keybindingsUpdated:
            let count = routed.count.map(Int.init) ?? (root["rules"] as? [Any])?.count ?? 0
            let event = HostKeybindingsUpdatedEvent(environmentID: environmentID, ruleCount: count, rawJSON: routed.rawJSON)
            onKeybindingsUpdated?(event)
            NotificationCenter.default.post(name: .goatLiveKeybindingsDidChange, object: nil, userInfo: ["event": event])

        case .signInChanged:
            let event = HostSignInChangedEvent(
                environmentID: environmentID, signedIn: (root["signedIn"] as? Bool) ?? (root["authenticated"] as? Bool),
                accountID: str(root["accountId"]) ?? str(root["userId"]), rawJSON: routed.rawJSON
            )
            onSignInChanged?(event)
            NotificationCenter.default.post(name: .goatLiveSignInDidChange, object: nil, userInfo: ["event": event])

        case .liveViewRemoteChanged:
            let event = HostLiveViewRemoteChangedEvent(
                environmentID: environmentID, targetEnvironmentID: resolvedEnv,
                active: (root["active"] as? Bool) ?? (root["connected"] as? Bool), rawJSON: routed.rawJSON
            )
            onLiveViewRemoteChanged?(event)
            NotificationCenter.default.post(name: .goatLiveViewRemoteDidChange, object: nil, userInfo: ["event": event])

        case .storageCleanupReport, .storageCleanupRun:
            let isRun = routed.kind == .storageCleanupRun
            let hasReport = isRun ? (root["report"] != nil && !(root["report"] is NSNull)) : (routed.ok ?? (root["report"] != nil && !(root["report"] is NSNull)))
            let event = HostStorageCleanupEvent(
                environmentID: environmentID, subID: routed.subID, isRun: isRun, hasReport: hasReport,
                status: str(root["status"]) ?? str((root["run"] as? [String: Any])?["status"]), rawJSON: routed.rawJSON
            )
            lock.withLock { storageCleanupByEnv[environmentID] = event }
            onStorageCleanupUpdated?(event)
            NotificationCenter.default.post(name: .goatLiveStorageCleanupDidChange, object: nil, userInfo: ["event": event])

        default:
            break
        }
    }
}
