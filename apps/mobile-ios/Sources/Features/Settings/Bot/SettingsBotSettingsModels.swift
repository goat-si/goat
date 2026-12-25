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
