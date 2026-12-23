import Foundation
import Observation

/// SettingsChannelsRouteScreen.tsx:76-129, 131-195.
@Observable @MainActor
final class SettingsBotChannelsModel {
    private let callbackScheme: String
    private let load: @MainActor () async throws -> SettingsBotChannelsSnapshot
    private let perform: @MainActor (SettingsBotChannelOperation) async throws -> SettingsBotChannelOperationResult
    private let listScopes: @MainActor (SettingsBotChannelPlatform, String) async throws -> [SettingsBotChannelScopeOption]
    private let listBots: @MainActor () async throws -> [SettingsBotChannelBotOption]
    private var authorize: @MainActor (URL) async throws -> URL = { _ in throw GoatCoreError.rpcFailure(message: "System authentication unavailable") }
    private var openTelegram: @MainActor (URL) async throws -> Void = { _ in throw GoatCoreError.rpcFailure(message: "Telegram unavailable") }
    private(set) var actionError: String?
    private(set) var actionFeedback: String?
    private(set) var lastLinkCode: (code: String, expiresAt: String, deepLinkURL: URL?)?
    private(set) var linkCodeConnectionID: String?
    private var linkCodes: [String: (code: String, expiresAt: String, deepLinkURL: URL?)] = [:]
    private func linkKey(platform: SettingsBotChannelPlatform, connectionID: String) -> String { platform.rawValue + "\u{0}" + connectionID }
    func linkCode(platform: SettingsBotChannelPlatform, connectionID: String) -> (code: String, expiresAt: String, deepLinkURL: URL?)? {
        linkCodes[linkKey(platform: platform, connectionID: connectionID)]
    }
    private var revision: UInt64 = 0
    private var busyActions: Set<String> = []
    private var activeOperationByConnection: [String: String] = [:]
    private func busyKey(_ key: String, revision: UInt64) -> String { "\(revision):" + key }
    private var refreshAfterConnect: Set<SettingsBotChannelPlatform> = []
    func shouldRefreshAfterConnect(_ platform: SettingsBotChannelPlatform) -> Bool { refreshAfterConnect.contains(platform) }
    private var feedbackByAction: [String: String] = [:]
    private var errorsByAction: [String: String] = [:]
    func feedback(platform: SettingsBotChannelPlatform, connectionID: String) -> String? {
        feedbackByAction["connection:" + linkKey(platform: platform, connectionID: connectionID)]
    }
    func actionFailure(platform: SettingsBotChannelPlatform, connectionID: String) -> String? {
        errorsByAction["connection:" + linkKey(platform: platform, connectionID: connectionID)]
    }
    func connectFeedback(_ platform: SettingsBotChannelPlatform) -> String? { feedbackByAction["connect:" + platform.rawValue] }
    func connectFailure(_ platform: SettingsBotChannelPlatform) -> String? { errorsByAction["connect:" + platform.rawValue] }
    func configurationFeedback(_ platform: SettingsBotChannelPlatform) -> String? { feedbackByAction["configure:" + platform.rawValue] }
    func configurationFailure(_ platform: SettingsBotChannelPlatform) -> String? { errorsByAction["configure:" + platform.rawValue] }
    var busy: Bool { loading || busyActions.contains { $0.hasPrefix("\(revision):") } }
    func isBusy(platform: SettingsBotChannelPlatform, connectionID: String) -> Bool {
        loading || busyActions.contains(busyKey("connection:" + linkKey(platform: platform, connectionID: connectionID), revision: revision))
    }
    func activeOperation(platform: SettingsBotChannelPlatform, connectionID: String) -> String? {
        activeOperationByConnection[busyKey("connection:" + linkKey(platform: platform, connectionID: connectionID), revision: revision)]
    }
    func activeLegacyOperation(connectionID: String) -> String? {
        activeOperationByConnection[busyKey("legacy:" + connectionID, revision: revision)]
    }
    func isConnecting(_ platform: SettingsBotChannelPlatform) -> Bool { loading || busyActions.contains(busyKey("connect:" + platform.rawValue, revision: revision)) }
    /// MobileBotChannelsParts.tsx:528-538: "Connecting..." only while this platform's connect runs, else the RN CTA.
    func connectButtonTitle(_ platform: SettingsBotChannelPlatform, count: Int) -> String {
        busyActions.contains(busyKey("connect:" + platform.rawValue, revision: revision))
            ? "Connecting..." : SettingsChannelPresentation.connectLabel(platform, count: count)
    }
    func isConfiguring(_ platform: SettingsBotChannelPlatform) -> Bool { loading || busyActions.contains(busyKey("configure:" + platform.rawValue, revision: revision)) }
    private func actionKey(_ operation: SettingsBotChannelOperation) -> String {
        switch operation {
        case let .testPing(platform, id), let .reconnect(platform, id), let .issueLinkCode(platform, id),
             let .unlinkUser(platform, id, _), let .updateRouting(platform, id, _):
            return "connection:" + linkKey(platform: platform, connectionID: id)
        case let .setScope(platform, id, _): return "connection:" + linkKey(platform: platform, connectionID: id)
        case let .setToolOptIns(id, _, _, _): return "connection:" + linkKey(platform: .slack, connectionID: id)
        case let .configureByob(platform, _, _, _, _): return "configure:" + platform.rawValue
        case let .startOAuth(platform, _), let .completeOAuth(platform, _, _): return "connect:" + platform.rawValue
        case let .legacyTestPing(id), let .legacyReconnect(id), let .legacyIssueLinkCode(id),
             let .legacyUnlinkUser(id, _), let .legacySetToolOptIns(id, _): return "legacy:" + id
        }
    }
    private(set) var snapshot: SettingsBotChannelsSnapshot?
    private(set) var error: String?
    private(set) var loading = false
    var filter: SettingsBotChannelPlatform?
    init(load: @escaping @MainActor () async throws -> SettingsBotChannelsSnapshot,
         callbackScheme: String = "goat2",
         run: @escaping @MainActor (SettingsBotChannelOperation) async throws -> SettingsBotChannelOperationResult = { _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "performBotChannelOperation")
         },
         acceptsScheme: @escaping @MainActor (String) -> Bool = { _ in true },
         listScopes: @escaping @MainActor (SettingsBotChannelPlatform, String) async throws -> [SettingsBotChannelScopeOption] = { _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "listBotChannelScopes")
         },
         listBots: @escaping @MainActor () async throws -> [SettingsBotChannelBotOption] = {
             throw GoatCoreError.coreBindingNotAttached(operation: "listBotChannelBots")
         }) {
        self.load = load
        self.perform = run
        self.callbackScheme = callbackScheme
        self.acceptsScheme = acceptsScheme
        self.listScopes = listScopes
        self.listBots = listBots
    }
    /// Whether this build registers a URL scheme (P12U-02: the one check for every return URL). The Settings builders
    /// pass GoatDeepLink.acceptsScheme; tests pass the set they need. The channels bridge accepts goat2-native and
    /// goat2-native-dev returns since its redeploy from goat2 d5287d171323 (issue #6662), so Slack and Discord follow
    /// this check alone.
    @ObservationIgnored private let acceptsScheme: @MainActor (String) -> Bool
    var canRetry: Bool {
        if case .offline = snapshot { return true }
        return error != nil
    }
    /// How soon the list is read again by itself, or nil while nothing on it is about to change: a connection that is
    /// connecting settles in seconds (TRANSITIONAL_REFRESH_MS, botChannelHostAdapter.ts), a computer comes back whenever.
    var recheckInterval: Duration? {
        switch snapshot {
        case .offline, .noComputer: return .seconds(5)
        case let .available(_, connections):
            return connections.contains { ["connecting", "reconnecting"].contains($0.status) } ? .seconds(2) : nil
        case let .legacySlack(.ready(_, config?)):
            return ["connecting", "reconnecting"].contains(config.status) ? .seconds(2) : nil
        default: return nil
        }
    }
    /// Reads the list again while it is about to change. The page restarts this when the interval changes.
    func followStatus(wait: @MainActor (Duration) async throws -> Void = { try await Task.sleep(for: $0) }) async {
        while !Task.isCancelled, let interval = recheckInterval {
            do { try await wait(interval) } catch { return }
            await recheck()
        }
    }
    /// A quiet read: it keeps link codes and messages, never shows a spinner, and gives way to anything the person does.
    func recheck() async {
        guard !busy else { return }
        let checked = revision
        guard let next = try? await load(), checked == revision, !busy, snapshot != next else { return }
        snapshot = next
        error = nil
    }
    var showsPlatforms: Bool { if case .available = snapshot { return true }; return false }
    var platforms: [SettingsBotChannelPlatform] { SettingsBotChannelPlatform.allCases }
    var notice: String? {
        if let error { return error }
        switch snapshot {
        case .noComputer: return "Pair a computer to connect Slack, Discord, or Telegram. Channels run on the computer GOAT Bot works from."
        case let .offline(computer): return "\(computer) is offline. Channel settings show here when it's back."
        case let .legacySlack(.desktopOnly(computer)): return "Slack on \(computer) is set up in the GOAT desktop app: Settings › Channels › Slack. There you paste the tokens, check the connection and make link codes. GOAT on this computer doesn't share Slack tokens or link codes with phones yet. You can still create the Slack app from here."
        case let .legacySlack(.unsupported(computer)): return "\(computer) can't run Slack. Update GOAT on it to connect Slack."
        case .legacySlack(.checking): return "Checking..."
        case let .legacySlack(.error(_, message)): return SettingsChannelPresentation.redact(message)
        case .legacySlack(.ready): return nil
        case .none: return "Checking..."
        case .available: return nil
        }
    }
    func setAuthorizationHandlers(authorize: @escaping @MainActor (URL) async throws -> URL,
                                  openTelegram: @escaping @MainActor (URL) async throws -> Void) {
        self.authorize = authorize; self.openTelegram = openTelegram
    }

    func loadChannelScopes(
        platform: SettingsBotChannelPlatform,
        connectionID: String
    ) async throws -> [SettingsBotChannelScopeOption] {
        try await listScopes(platform, connectionID)
    }

    func loadBotOptions() async throws -> [SettingsBotChannelBotOption] {
        try await listBots()
    }
    func canConnect(_ platform: SettingsBotChannelPlatform) -> Bool {
        platform == .telegram || acceptsScheme(callbackScheme)
    }
    func connect(_ platform: SettingsBotChannelPlatform) async {
        let key = "connect:" + platform.rawValue
        let actionRevision = revision
        let activeKey = busyKey(key, revision: actionRevision)
        guard !loading, !busyActions.contains(activeKey), canConnect(platform) else { return }
        busyActions.insert(activeKey)
        defer { busyActions.remove(activeKey) }
        actionError = nil; actionFeedback = nil
        refreshAfterConnect.remove(platform)
        errorsByAction.removeValue(forKey: key); feedbackByAction.removeValue(forKey: key)
        do {
            let start: SettingsBotChannelOperationResult
            do {
                start = try await perform(.startOAuth(platform: platform, callbackOrigin: platform == .telegram ? nil : "\(callbackScheme)://oauth/callback"))
            } catch {
                throw SettingsChannelConnectFailure(message: Self.hostMessage(error))
            }
            guard actionRevision == revision else { return }
            let url: URL, state: String, botHandle: String?, stateRef: String?
            switch start {
            case let .oauthStart(value, token, handle):
                (url, state, botHandle, stateRef) = (value, token, handle, nil)
            case let .oauthStartWithReference(value, token, reference, handle):
                (url, state, botHandle, stateRef) = (value, token, handle, reference)
            default: throw SettingsChannelConnectFailure(message: "The computer did not return an onboarding URL.")
            }
            if platform == .telegram {
                guard let scheme = url.scheme?.lowercased(), scheme == "tg" ||
                        (scheme == "https" && ["t.me", "telegram.me"].contains(url.host?.lowercased() ?? "")) else {
                    throw SettingsChannelConnectFailure(message: "Telegram deep-link URL was rejected.")
                }
                do { try await openTelegram(url) } catch {
                    throw SettingsChannelConnectFailure(message: "Couldn't open Telegram on this device.")
                }
                guard actionRevision == revision else { return }
                refreshAfterConnect.insert(platform)
                let handle = botHandle?.trimmingCharacters(in: .whitespacesAndNewlines)
                let resolvedHandle = handle.flatMap { $0.isEmpty ? nil : $0 } ?? "trygoat_ai_bot"
                actionFeedback = "Opened @\(resolvedHandle) in Telegram. Tap Start there, then refresh to see your chat."
                feedbackByAction[key] = actionFeedback
            } else {
                guard url.scheme?.lowercased() == "https", url.host != nil, url.user == nil else {
                    throw SettingsChannelConnectFailure(message: Self.browserFallback)
                }
                let callback: URL
                do { callback = try await authorize(url) } catch SettingsChannelAuthorizationError.cancelled {
                    throw SettingsChannelAuthorizationError.cancelled
                } catch {
                    throw SettingsChannelConnectFailure(message: Self.message(error, fallback: Self.browserFallback))
                }
                guard actionRevision == revision else { return }
                let parsed: (state: String, handoff: String)
                do {
                    parsed = try SettingsChannelOAuthCallback.parse(callback, expectedScheme: callbackScheme, expectedState: state, expectedStateRef: stateRef)
                } catch {
                    throw SettingsChannelConnectFailure(message: Self.message(error, fallback: "Malformed OAuth callback URL."))
                }
                let result: SettingsBotChannelOperationResult
                do {
                    result = try await perform(.completeOAuth(platform: platform, state: parsed.state, handoffCode: parsed.handoff))
                } catch {
                    throw SettingsChannelConnectFailure(message: Self.hostMessage(error))
                }
                guard actionRevision == revision else { return }
                guard case let .connection(connection) = result else {
                    // RN refreshes, then reports the missing connection (useMobileBotChannels.ts:362-368). The refresh
                    // clears action errors, so the sentence is set after it.
                    await refresh(preservingSnapshotOnFailure: true)
                    actionError = "The computer finished OAuth without returning the connection."
                    errorsByAction[key] = actionError
                    return
                }
                applyConnection(connection)
                actionFeedback = "Connected \(connection.name)."
                feedbackByAction[key] = actionFeedback
            }
        } catch SettingsChannelAuthorizationError.cancelled {
            guard actionRevision == revision else { return }
            actionFeedback = "Connection was cancelled."
            feedbackByAction[key] = actionFeedback
        } catch let failure as SettingsChannelConnectFailure {
            guard actionRevision == revision else { return }
            actionError = failure.message
            errorsByAction[key] = actionError
        } catch {
            guard actionRevision == revision else { return }
            actionError = Self.hostMessage(error)
            errorsByAction[key] = actionError
        }
    }
    private func operationKindTag(_ operation: SettingsBotChannelOperation) -> String {
        switch operation {
        case .testPing, .legacyTestPing: "ping"
        case .reconnect, .legacyReconnect: "reconnect"
        case .issueLinkCode, .legacyIssueLinkCode: "link"
        case .unlinkUser, .legacyUnlinkUser: "unlink"
        case .updateRouting: "routing"
        case .setScope: "scope"
        case .configureByob: "byob"
        case .setToolOptIns, .legacySetToolOptIns: "tools"
        case .startOAuth, .completeOAuth: "oauth"
        }
    }

    @discardableResult
    func run(_ operation: SettingsBotChannelOperation) async -> Bool {
        let key = actionKey(operation)
        let actionRevision = revision
        let activeKey = busyKey(key, revision: actionRevision)
        guard !loading, !busyActions.contains(activeKey) else { return false }
        busyActions.insert(activeKey)
        activeOperationByConnection[activeKey] = operationKindTag(operation)
        defer {
            busyActions.remove(activeKey)
            activeOperationByConnection.removeValue(forKey: activeKey)
        }
        actionError = nil; actionFeedback = nil
        errorsByAction.removeValue(forKey: key); feedbackByAction.removeValue(forKey: key)
        switch operation {
        case let .issueLinkCode(platform, id):
            lastLinkCode = nil; linkCodeConnectionID = nil; linkCodes.removeValue(forKey: linkKey(platform: platform, connectionID: id))
        case let .legacyIssueLinkCode(id):
            lastLinkCode = nil; linkCodeConnectionID = nil; linkCodes.removeValue(forKey: linkKey(platform: .slack, connectionID: id))
        default: break
        }
        var completedFeedback: String?
        do {
            let result = try await perform(operation)
            guard actionRevision == revision else { return false }
            switch result {
            case .oauthStart, .oauthStartWithReference: throw GoatCoreError.rpcFailure(message: "Unexpected channel result")
            case let .connection(updated):
                applyConnection(updated)
                switch operation {
                case .configureByob: actionFeedback = "Saved custom bot connection."
                case .updateRouting: actionFeedback = "Saved bot binding."
                case .reconnect: actionFeedback = "Reconnect requested."
                default: actionFeedback = "Channel settings saved."
                }
                completedFeedback = actionFeedback
                feedbackByAction[key] = actionFeedback
            case let .ping(ok, message, connection):
                if let connection { applyPingedConnection(connection) }
                let shown = message.map(SettingsChannelPresentation.redact)
                guard ok else {
                    actionError = shown ?? Self.pingUnanswered(operation)
                    errorsByAction[key] = actionError
                    return false
                }
                actionFeedback = shown
                completedFeedback = shown
                feedbackByAction[key] = shown
            case let .message(message):
                actionFeedback = SettingsChannelPresentation.redact(message)
                completedFeedback = actionFeedback
                feedbackByAction[key] = actionFeedback
            case let .linkCode(code, expiresAt, deepLinkURL):
                lastLinkCode = (code, expiresAt, deepLinkURL)
                switch operation {
                case let .issueLinkCode(platform, connectionID):
                    linkCodeConnectionID = connectionID
                    linkCodes[linkKey(platform: platform, connectionID: connectionID)] = (code, expiresAt, deepLinkURL)
                case let .legacyIssueLinkCode(connectionID):
                    linkCodeConnectionID = connectionID
                    linkCodes[linkKey(platform: .slack, connectionID: connectionID)] = (code, expiresAt, deepLinkURL)
                default: break
                }
            }
            let needsRefresh: Bool
            switch operation {
            case .configureByob: needsRefresh = true
            case .unlinkUser, .legacyUnlinkUser, .legacySetToolOptIns, .updateRouting, .setScope, .setToolOptIns:
                if case .connection = result { needsRefresh = false } else { needsRefresh = true }
            default: needsRefresh = false
            }
            if needsRefresh {
                let expectedRevision = revision &+ 1
                await refresh(preservingSnapshotOnFailure: true)
                guard revision == expectedRevision else { return false }
                if error != nil {
                    actionError = "The action could not be completed. Try again."
                    actionFeedback = nil
                    errorsByAction[key] = actionError
                    return false
                }
            }
            if let completedFeedback { feedbackByAction[key] = completedFeedback }
            return true
        } catch {
            guard actionRevision == revision else { return false }
            actionError = SettingsBotErrorFormatter.message(error, fallback: "The action could not be completed. Try again.")
            errorsByAction[key] = actionError
            return false
        }
    }
    private func applyConnection(_ updated: SettingsBotChannelConnection) {
        guard case let .available(computer, existing) = snapshot else { return }
        var connections = existing
        if let index = connections.firstIndex(where: { $0.id == updated.id && $0.platform == updated.platform }) {
            connections[index] = updated
        } else { connections.append(updated) }
        snapshot = .available(computer: computer, connections: connections)
    }
    /// A ping answers with the connection alone, so the linked accounts already on screen stay.
    private func applyPingedConnection(_ pinged: SettingsBotChannelConnection) {
        guard case let .available(_, existing) = snapshot,
              let shown = existing.first(where: { $0.id == pinged.id && $0.platform == pinged.platform }) else { return }
        var updated = pinged
        updated.linkedUsers = shown.linkedUsers
        applyConnection(updated)
    }
    private static func pingUnanswered(_ operation: SettingsBotChannelOperation) -> String {
        if case let .testPing(platform, _) = operation { return "\(platform.label) did not answer the ping." }
        return "Slack did not answer the ping."
    }
    func refresh(preservingSnapshotOnFailure: Bool = false) async {
        revision &+= 1
        let requestRevision = revision
        loading = true; error = nil; actionError = nil; actionFeedback = nil
        linkCodes.removeAll(); lastLinkCode = nil; linkCodeConnectionID = nil
        feedbackByAction.removeAll(); errorsByAction.removeAll(); refreshAfterConnect.removeAll()
        do {
            let next = try await load()
            guard requestRevision == revision else { return }
            snapshot = next
        } catch {
            guard requestRevision == revision else { return }
            if !preservingSnapshotOnFailure { snapshot = nil }
            // The computer's own words when it gave any (useMobileBotChannels.ts:137), without tokens. A save whose reload
            // fails keeps its own general message (SettingsBotRegressionTests).
            self.error = SettingsChannelPresentation.loadFailure(error)
        }
        loading = false
    }
}

/// SettingsGoatBotRouteScreen.tsx:76-179.
@Observable @MainActor
final class SettingsBotHomeModel {
    private let load: @MainActor () async throws -> SettingsBotHomeSnapshot
    private let changeHome: @MainActor (String) async throws -> Void
    private(set) var snapshot: SettingsBotHomeSnapshot?
    private(set) var error: String?
    private(set) var busy = false
    let alerts: SettingsBotAlertsModel?
    let profile: (@MainActor (String) -> SettingsBotProfileModel)?
    let models: (@MainActor (String) -> SettingsBotModelsModel)?
    let proactive: (@MainActor (String) -> SettingsBotProactiveModel)?
    let api: (@MainActor (String) -> SettingsBotApiModel)?
    let tools: (@MainActor (String) -> SettingsBotToolsModel)?
    init(load: @escaping @MainActor () async throws -> SettingsBotHomeSnapshot,
         changeHome: @escaping @MainActor (String) async throws -> Void,
         alerts: SettingsBotAlertsModel? = nil,
         profile: (@MainActor (String) -> SettingsBotProfileModel)? = nil,
         models: (@MainActor (String) -> SettingsBotModelsModel)? = nil,
         proactive: (@MainActor (String) -> SettingsBotProactiveModel)? = nil,
         api: (@MainActor (String) -> SettingsBotApiModel)? = nil,
         tools: (@MainActor (String) -> SettingsBotToolsModel)? = nil) {
        self.load = load; self.changeHome = changeHome; self.alerts = alerts; self.profile = profile
        self.models = models; self.proactive = proactive; self.api = api; self.tools = tools
    }
    var targets: [SettingsBotHomeTarget] { snapshot?.targets.filter { $0.supportsHome && $0.supportsBot } ?? [] }
    static func offlineSwitchTargets(_ snapshot: SettingsBotHomeSnapshot) -> [SettingsBotHomeTarget] {
        guard !snapshot.supported, snapshot.resolutionKnown, let homeID = snapshot.homeID,
              !snapshot.targets.contains(where: { $0.id == homeID && $0.connected }) else { return [] }
        return snapshot.targets.filter { $0.id != homeID && $0.connected && $0.supportsBot }
    }
    var homeStatus: String {
        guard let snapshot else { return "Loading…" }
        guard snapshot.resolutionKnown else { return "Loading…" }
        guard let id = snapshot.homeID else { return "Not chosen yet" }
        guard let target = snapshot.targets.first(where: { $0.id == id }) else {
            return "Not connected (\(id.prefix(8)))"
        }
        return target.connected ? target.label : "Waiting for \(target.label)"
    }
    func canSelectHome(_ id: String) -> Bool {
        guard snapshot?.supported == true, snapshot?.resolutionKnown == true, !busy,
              let target = targets.first(where: { $0.id == id }) else { return false }
        return target.connected && target.writable
    }
    func refresh() async {
        do {
            snapshot = try await load(); error = nil
            if snapshot?.supported == true { await alerts?.refresh() }
        } catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "The action could not be completed. Try again.") }
    }
    func selectHome(_ id: String) async {
        guard canSelectHome(id) else { return }
        busy = true; error = nil
        do { try await changeHome(id); await refresh() } catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "The action could not be completed. Try again.") }
        busy = false
    }
}

/// SettingsConnectorsRouteScreen.tsx:449-488, 498-613.
@Observable @MainActor
final class SettingsBotConnectorsModel {
    let callbackScheme: String
    private let load: @MainActor () async throws -> SettingsBotConnectorsSnapshot
    private let canOpen: @MainActor (SettingsRouteName) -> Bool
    private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    private let setEnabled: @MainActor (String, Bool) async throws -> Void
    private let performAction: @MainActor (SettingsConnectorAction) async throws -> URL?
    private let performDetailAction: @MainActor (SettingsConnectorDetailAction) async throws -> Void
    private var openURL: @MainActor (URL) async throws -> Void
    private(set) var snapshot: SettingsBotConnectorsSnapshot?
    private(set) var error: String?
    private var revision: UInt64 = 0
    private var busyRevision: UInt64?
    private var pendingOAuthState: String?
    private var loading = false
    /// The paired computers and the one this page shows. Empty when the client does not tell them apart.
    private(set) var computers: [SettingsConnectorComputer] = []
    private(set) var selectedComputerID: String?
    @ObservationIgnored private let computerService: (any SettingsConnectorComputersServing)?
    @ObservationIgnored private let detailService: (any SettingsConnectorDetailsServing)?
    @ObservationIgnored private let preferredComputerID: String?
    let signIn: SettingsConnectorSignInFlow
    var selectedComputer: SettingsConnectorComputer? { computers.first { $0.id == selectedComputerID } }
    var busy: Bool { loading || busyRevision == revision }
    init(load: @escaping @MainActor () async throws -> SettingsBotConnectorsSnapshot,
         canOpen: @escaping @MainActor (SettingsRouteName) -> Bool,
         onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void,
         callbackScheme: String = "goat2",
         setEnabled: @escaping @MainActor (String, Bool) async throws -> Void = { _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "setBotSettingsConnectorEnabled")
         }, perform: @escaping @MainActor (SettingsConnectorAction) async throws -> URL? = { _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "performSettingsConnectorAction")
         }, openURL: @escaping @MainActor (URL) async throws -> Void = { _ in
             throw GoatCoreError.rpcFailure(message: "System browser unavailable")
         }, acceptsScheme: @escaping @MainActor (String) -> Bool = { _ in true },
         computerService: (any SettingsConnectorComputersServing)? = nil,
         performDetail: @escaping @MainActor (SettingsConnectorDetailAction) async throws -> Void = { _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "performSettingsConnectorDetailAction")
         },
         detailService: (any SettingsConnectorDetailsServing)? = nil,
         preferredComputerID: String? = nil,
         signIn: SettingsConnectorSignInFlow = SettingsConnectorSignInFlow()) {
        self.preferredComputerID = preferredComputerID
        self.signIn = signIn
        self.load = load; self.canOpen = canOpen; self.onOpen = onOpen; self.callbackScheme = callbackScheme; self.setEnabled = setEnabled; self.performAction = perform; self.openURL = openURL
        self.performDetailAction = performDetail
        self.computerService = computerService
        self.detailService = detailService
        self.acceptsScheme = acceptsScheme
    }
    /// Whether this build registers a URL scheme (P12U-02; the Settings builders pass GoatDeepLink.acceptsScheme). Hosts with goat2 #6717 accept goat2-native and
    /// goat2-native-dev connector returns; the client cannot tell an older host, so the button shows and the host's
    /// refusal is surfaced (hostRefusal).
    @ObservationIgnored private let acceptsScheme: @MainActor (String) -> Bool
    /// RN runPost (useMobileConnectors.ts:358-376): the host's own redacted message, else "Request failed.".
    static func hostRefusal(_ error: any Error) -> String {
        SettingsBotErrorFormatter.message(error, fallback: SettingsConnectorText.requestFailed.string())
    }
    var showsLoadedContent: Bool { snapshot != nil }
    var canStartOAuth: Bool { acceptsScheme(callbackScheme) }
    func handleOAuthReturn(_ url: URL) async {
        if await finishGuide(returning: url) { return }
        guard let state = pendingOAuthState, acceptsScheme(callbackScheme),
              let result = SettingsConnectorOAuthReturn.parse(url, scheme: callbackScheme, expectedState: state) else { return }
        pendingOAuthState = nil
        let expectedRevision = revision &+ 1
        await refresh()
        guard revision == expectedRevision else { return }
        if result == "error" { error = SettingsConnectorText.signInIncomplete.string() }
    }
    func setOpenURL(_ handler: @escaping @MainActor (URL) async throws -> Void) { openURL = handler }
    func openInBrowser(_ url: URL) async throws { try await openURL(url) }
    func canOpenBuiltIn(platform: String) -> Bool {
        canOpen(platform == "github" ? .settingsEnvironmentSourceControl : .settingsChannels)
    }
    func openBuiltIn(platform: String) {
        guard canOpenBuiltIn(platform: platform) else { return }
        onOpen(SettingsRouteRequest(platform == "github" ? .settingsEnvironmentSourceControl : .settingsChannels))
    }
    @discardableResult
    func perform(_ action: SettingsConnectorAction) async -> Bool {
        guard !busy else { return false }
        if case let .startOAuth(server, scheme) = action {
            guard canStartOAuth, scheme == callbackScheme, googleConsentAllows(server), await googleConsentIsRecorded(server) else { return false }
            if signIn.authorize != nil { return await runSignIn(server) }
        }
        let actionRevision = revision
        busyRevision = actionRevision
        defer { if busyRevision == actionRevision { busyRevision = nil } }
        error = nil
        do {
            let url = try await send(action)
            guard revision == actionRevision else { return false }
            if case let .revokeOAuth(server) = action {
                if signIn.notice?.connectorID == server { dismissSignInNotice() }
                await withdrawGoogleConsent(server)
                guard revision == actionRevision else { return false }
            }
            if case .startOAuth = action {
                let address = try SettingsConnectorSignInAddress(url)
                pendingOAuthState = address.state
                try await openURL(address.url)
                guard revision == actionRevision else { return false }
            }
            let expectedRevision = revision &+ 1
            await refresh(preservingSnapshotOnFailure: true)
            return revision == expectedRevision && error == nil
        } catch {
            guard revision == actionRevision else { return false }
            if case .startOAuth = action { pendingOAuthState = nil }
            self.error = Self.hostRefusal(error)
            return false
        }
    }
    func send(_ action: SettingsConnectorAction) async throws -> URL? {
        guard let computerService, let selectedComputerID else { return try await performAction(action) }
        return try await computerService.performConnectorAction(environmentID: selectedComputerID, action)
    }
    /// Asks the computer on screen for a sign-in address, and opens nothing.
    func requestSignInAddress(_ connectorID: String) async -> Result<SettingsConnectorSignInAddress, SettingsConnectorRequestFailure> {
        switch await sendStep(.startOAuth(server: connectorID, mobileScheme: callbackScheme)) {
        case .success(let url):
            do { return .success(try SettingsConnectorSignInAddress(url)) } catch { return .failure(.init(message: Self.hostRefusal(error))) }
        case .failure(let failure): return .failure(failure)
        }
    }
    /// One step of a longer flow: it keeps the page as it is.
    func sendStep(_ action: SettingsConnectorAction) async -> Result<URL?, SettingsConnectorRequestFailure> {
        guard !busy else { return .failure(.init(message: nil)) }
        let actionRevision = revision
        busyRevision = actionRevision
        defer { if busyRevision == actionRevision { busyRevision = nil } }
        error = nil
        do {
            let url = try await send(action)
            guard revision == actionRevision else { return .failure(.init(message: nil)) }
            return .success(url)
        } catch {
            return .failure(.init(message: revision == actionRevision ? Self.hostRefusal(error) : nil))
        }
    }
    var canOpenChannels: Bool { canOpen(.settingsChannels) }
    func openChannels() { if canOpenChannels { onOpen(SettingsRouteRequest(.settingsChannels)) } }
    func canOpenSettingsPage(_ name: SettingsRouteName) -> Bool { canOpen(name) }
    func openSettingsPage(_ name: SettingsRouteName) { if canOpen(name) { onOpen(SettingsRouteRequest(name)) } }

    @discardableResult
    func performDetail(_ action: SettingsConnectorDetailAction) async -> Bool {
        guard !busy else { return false }
        if case let .completeOAuthCallback(callbackURL) = action,
           SettingsConnectorOAuthReturn.pastedCallbackURL(callbackURL) == nil {
            error = SettingsConnectorL10n.invalidCallback(GoatL10n.activeLocale)
            return false
        }
        let actionRevision = revision
        busyRevision = actionRevision
        defer { if busyRevision == actionRevision { busyRevision = nil } }
        error = nil
        do {
            try await send(action)
            guard revision == actionRevision else { return false }
            let expectedRevision = revision &+ 1
            await refresh(preservingSnapshotOnFailure: true)
            if case let .revokeBotReadOnlyAllow(record) = action {
                removeReadOnlyAllow(record)
            }
            return revision == expectedRevision && error == nil
        } catch {
            guard revision == actionRevision else { return false }
            self.error = Self.hostRefusal(error)
            return false
        }
    }

    private func send(_ action: SettingsConnectorDetailAction) async throws {
        guard let detailService, let selectedComputerID else { return try await performDetailAction(action) }
        try await detailService.performConnectorDetailAction(environmentID: selectedComputerID, action)
    }

    /// One step of a longer flow: it keeps the page as it is.
    func sendStep(_ action: SettingsConnectorDetailAction) async -> Result<Void, SettingsConnectorRequestFailure> {
        guard !busy else { return .failure(.init(message: nil)) }
        let actionRevision = revision
        busyRevision = actionRevision
        defer { if busyRevision == actionRevision { busyRevision = nil } }
        do {
            try await send(action)
            return revision == actionRevision ? .success(()) : .failure(.init(message: nil))
        } catch {
            return .failure(.init(message: revision == actionRevision ? Self.hostRefusal(error) : nil))
        }
    }

    enum InstructionsSave: Equatable { case saved(String), changedElsewhere(String), failed }

    /// Reads the computer's own text first, so an open page never puts old words back.
    func saveInstructions(_ text: String, connectorID: String, editedFrom original: String) async -> InstructionsSave {
        guard !busy else { return .failed }
        await refresh(preservingSnapshotOnFailure: true)
        guard error == nil, let current = instructions(of: connectorID) else { return .failed }
        guard current == original else { return .changedElsewhere(current) }
        let action = SettingsConnectorDetailAction.updateConnector(connectorID: connectorID, customInstructions: text, accountAction: nil)
        guard await performDetail(action) else { return .failed }
        // The computer may trim what it stores.
        return .saved(instructions(of: connectorID) ?? text)
    }

    private func instructions(of connectorID: String) -> String? {
        connectors.first { $0.id == connectorID }.map { $0.customInstructions ?? "" }
    }

    @discardableResult
    func submitCallbackURL(_ rawURL: String) async -> Bool {
        guard let callback = SettingsConnectorOAuthReturn.pastedCallbackURL(rawURL) else {
            error = SettingsConnectorL10n.invalidCallback(GoatL10n.activeLocale)
            return false
        }
        // The try it belongs to knows its app, and asks about Google data where that is needed.
        if signIn.notice?.attempt?.address.accepts(rawURL) == true { finishWithAddress() }
        if signIn.attempt?.isGuided == true, signIn.attempt?.address.accepts(rawURL) == true { return await submitGuideAddress(rawURL) }
        guard !callback.isFromGoogle else {
            error = ConnectAppsText.guideWrongAddress.string()
            return false
        }
        let succeeded = await performDetail(.completeOAuthCallback(callbackURL: callback.url))
        if callback.hasProviderError {
            error = SettingsConnectorL10n.providerError(GoatL10n.activeLocale)
            return false
        }
        return succeeded
    }

    private func removeReadOnlyAllow(_ record: SettingsConnectorBotReadOnlyAllow) {
        guard case let .detailed(connectors, bots, grants, approvals, builtIns, catalog) = snapshot else { return }
        let updated = connectors.map { connector in
            guard connector.id == record.connectorID else { return connector }
            return SettingsBotConnector(
                id: connector.id, displayName: connector.displayName, enabled: connector.enabled,
                onboardingState: connector.onboardingState, health: connector.health, healthDetail: connector.healthDetail,
                oauthSupported: connector.oauthSupported, surfaceHash: connector.surfaceHash, catalogPresetID: connector.catalogPresetID,
                customInstructions: connector.customInstructions, accounts: connector.accounts, connectorTools: connector.connectorTools,
                toolTiers: connector.toolTiers, botReadOnlyAllows: connector.botReadOnlyAllows.filter { $0 != record },
                defaultWriteTier: connector.defaultWriteTier
            )
        }
        snapshot = .detailed(connectors: updated, bots: bots, grants: grants, approvals: approvals, builtIns: builtIns, catalog: catalog)
    }
    func refresh(preservingSnapshotOnFailure: Bool = false) async {
        if !preservingSnapshotOnFailure { pendingOAuthState = nil }
        revision &+= 1
        let requestRevision = revision
        loading = true
        do {
            guard let next = try await loadSnapshot(requestRevision), revision == requestRevision else { return }
            snapshot = next; error = nil
            if next != .noComputer { signIn.consent.reconcile(computerID: selectedComputerID, connectors: connectors) }
        } catch {
            guard revision == requestRevision else { return }
            if !preservingSnapshotOnFailure { snapshot = nil }
            // Keep generic refresh fallback per SettingsBotRegressionTests.connectorRefreshFailureKeepsLoadedViewAndDoesNotSucceed.
            self.error = if let computer = selectedComputer, !computer.connected {
                SettingsConnectorText.selectedOffline.format(GoatL10n.activeLocale, computer.label)
            } else {
                SettingsConnectorText.actionFailed.string()
            }
        }
        loading = false
    }
    /// Nil when a newer refresh took over. The first connected computer is shown until the person picks one, and a picked
    /// one stays while it is paired, even offline.
    private func loadSnapshot(_ requestRevision: UInt64) async throws -> SettingsBotConnectorsSnapshot? {
        guard let computerService, let listed = try await computerService.connectorComputers() else { return try await load() }
        guard revision == requestRevision else { return nil }
        computers = listed
        if selectedComputer == nil {
            let preferred = listed.first { $0.id == preferredComputerID }
            selectedComputerID = (preferred ?? listed.first(where: \.connected) ?? listed.first)?.id
            snapshot = nil
            signIn.showOtherComputer()
        }
        guard let selectedComputerID else { return .noComputer }
        return try await computerService.loadConnectors(environmentID: selectedComputerID)
    }
    /// Shows another computer. Its connectors replace the old ones at once, so none is shown under the wrong name.
    func selectComputer(_ id: String) async {
        guard id != selectedComputerID, busyRevision != revision, computers.contains(where: { $0.id == id }) else { return }
        selectedComputerID = id
        signIn.showOtherComputer()
        snapshot = nil
        error = nil
        await refresh()
    }
    func toggle(_ connector: SettingsBotConnector) async {
        guard !busy, connector.onboardingState != "pending_approval" else { return }
        let actionRevision = revision
        busyRevision = actionRevision
        defer { if busyRevision == actionRevision { busyRevision = nil } }
        do {
            if let computerService, let selectedComputerID {
                try await computerService.setConnectorEnabled(environmentID: selectedComputerID, id: connector.id, enabled: !connector.enabled)
            } else {
                try await setEnabled(connector.id, !connector.enabled)
            }
            guard revision == actionRevision else { return }
            await refresh(preservingSnapshotOnFailure: true)
        } catch {
            guard revision == actionRevision else { return }
            self.error = Self.hostRefusal(error)
        }
    }
}

/// A start reply this client will not open (RN opens only an https authorization URL and otherwise does nothing).
enum SettingsConnectorOAuthStartError: Error {
    case invalidAuthorizationURL
    case missingState
}
/// A channel connect step that failed, with RN's sentence for it (runConnectPlatformFlow, useMobileBotChannels.ts:218-373).
struct SettingsChannelConnectFailure: Error {
    let message: String
}

/// Extracts and redacts host RPC rejection messages for Settings Bot models (`S1-P1-5`),
/// falling back to a concise caller-supplied message only when the error carries no host detail.
enum SettingsBotErrorFormatter {
    static func message(_ error: any Error, fallback: String) -> String {
        if case let .rpcFailure(raw) = error as? GoatCoreError {
            let redacted = SettingsChannelPresentation.redact(raw).trimmingCharacters(in: .whitespacesAndNewlines)
            if !redacted.isEmpty { return redacted }
        }
        return fallback
    }
}

extension SettingsBotChannelsModel {
    static let browserFallback = "Couldn't open system browser."
    /// RN host_error: the computer's message with secrets redacted; a call that got no answer reads as unreachable
    /// (useMobileBotChannels.ts:290-295,388).
    static func hostMessage(_ error: any Error) -> String {
        message(error, fallback: "Couldn't reach the computer. Try again.")
    }
    static func message(_ error: any Error, fallback: String) -> String {
        SettingsBotErrorFormatter.message(error, fallback: fallback)
    }
}
