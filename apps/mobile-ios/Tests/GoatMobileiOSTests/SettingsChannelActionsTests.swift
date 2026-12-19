import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings channel management")
struct SettingsChannelActionsTests {
    @Test func reconnectAndLinkCodeForwardConnectionIdentity() async {
        var operations: [SettingsBotChannelOperation] = []
        let model = SettingsBotChannelsModel(load: { .available(computer: "Studio", connections: []) }, run: { operation in
            operations.append(operation)
            return .message("Done")
        })
        await model.run(.reconnect(platform: .slack, connectionID: "workspace"))
        await model.run(.issueLinkCode(platform: .slack, connectionID: "workspace"))
        #expect(operations == [.reconnect(platform: .slack, connectionID: "workspace"), .issueLinkCode(platform: .slack, connectionID: "workspace")])
    }

    @Test func failedOperationShowsErrorAndDoesNotPretendSuccess() async {
        let model = SettingsBotChannelsModel(load: { .available(computer: "Studio", connections: []) }, run: { _ in
            throw GoatCoreError.rpcFailure(message: "No response")
        })
        await model.run(.testPing(platform: .discord, connectionID: "server"))
        #expect(model.actionError != nil)
        #expect(model.actionFeedback == nil)
    }
}

extension SettingsChannelActionsTests {
    @Test func linkCodeResultIsAvailableForDisplay() async {
        let model = SettingsBotChannelsModel(load: { .available(computer: "Studio", connections: []) }, run: { _ in
            .linkCode(code: "ABCD", expiresAt: "soon", deepLinkURL: nil)
        })
        await model.run(.issueLinkCode(platform: .telegram, connectionID: "bot"))
        #expect(model.lastLinkCode?.code == "ABCD")
        #expect(model.actionError == nil)
    }
}

extension SettingsChannelActionsTests {
    @Test func legacySlackDesktopOnlyExplainsWhereToFinish() async {
        let model = SettingsBotChannelsModel(load: { .legacySlack(.desktopOnly(computer: "Studio")) })
        await model.refresh()
        #expect(model.notice?.contains("Settings › Channels › Slack") == true)
        #expect(!model.showsPlatforms)
    }
}

extension SettingsChannelActionsTests {
    @Test func legacySlackToolOptInsAreForwarded() async {
        var operations: [SettingsBotChannelOperation] = []
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { operation in
            operations.append(operation)
            return .message("Saved")
        })
        let options = SettingsSlackToolOptIns(members: true, history: true, search: false, historyChannelIDs: ["C123"])
        await model.run(.legacySetToolOptIns(connectionID: "slack", toolOptIns: options))
        #expect(operations == [.legacySetToolOptIns(connectionID: "slack", toolOptIns: options)])
    }
}

extension SettingsChannelActionsTests {
    @Test func oauthRejectsWrongStateBeforeCompletion() async {
        var operations: [SettingsBotChannelOperation] = []
        let model = SettingsBotChannelsModel(load: { .available(computer: "Studio", connections: []) }, run: { operation in
            operations.append(operation)
            return .oauthStart(url: URL(string: "https://example.com/oauth")!, state: "expected-state-123456", botHandle: nil)
        })
        model.setAuthorizationHandlers(authorize: { _ in URL(string: "goat2://oauth/callback?state=wrong&handoff=token")! }, openTelegram: { _ in })
        await model.connect(.slack)
        #expect(operations.count == 1)
        #expect(model.actionError != nil)
    }
}

extension SettingsChannelActionsTests {
    @Test func telegramRejectsUntrustedDeepLink() async {
        var opened: [URL] = []
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { _ in
            .oauthStart(url: URL(string: "https://example.com/bot")!, state: "state", botHandle: nil)
        })
        model.setAuthorizationHandlers(authorize: { _ in throw GoatCoreError.rpcFailure(message: "Unexpected") }, openTelegram: { opened.append($0) })
        await model.connect(.telegram)
        #expect(opened.isEmpty)
        #expect(model.actionError != nil)
    }
}

extension SettingsChannelActionsTests {
    @Test func oauthCompletesOnlyAfterValidCallback() async {
        var operations: [SettingsBotChannelOperation] = []
        let connection = SettingsBotChannelConnection(id: "team", platform: .slack, name: "Team", status: "connected")
        let model = SettingsBotChannelsModel(load: { .available(computer: "Studio", connections: [connection]) }, run: { operation in
            operations.append(operation)
            if case .startOAuth = operation {
                return .oauthStart(url: URL(string: "https://example.com/oauth")!, state: "expected-state-123456", botHandle: nil)
            }
            return .connection(connection)
        })
        model.setAuthorizationHandlers(authorize: { _ in URL(string: "goat2://oauth/callback?state=expected-state-123456&handoff=example")! }, openTelegram: { _ in })
        await model.connect(.slack)
        #expect(operations == [.startOAuth(platform: .slack, callbackOrigin: "goat2://oauth/callback"), .completeOAuth(platform: .slack, state: "expected-state-123456", handoffCode: "example")])
        #expect(model.actionError == nil)
    }
}

extension SettingsChannelActionsTests {
    @Test func routingUpdateForwardsAllBindings() async {
        var captured: SettingsBotChannelOperation?
        let bindings = [SettingsBotChannelBinding(scopeID: "C123", botID: "bot")]
        let model = SettingsBotChannelsModel(load: { .available(computer: "Studio", connections: []) }, run: { operation in
            captured = operation
            return .message("Saved")
        })
        await model.run(.updateRouting(platform: .slack, connectionID: "team", bindings: bindings))
        #expect(captured == .updateRouting(platform: .slack, connectionID: "team", bindings: bindings))
    }
}

extension SettingsChannelActionsTests {
    @Test func customBotCredentialsAreForwardedOnlyToClient() async {
        var captured: SettingsBotChannelOperation?
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { action in
            captured = action
            return .message("Saved")
        })
        await model.run(.configureByob(platform: .slack, connectionID: nil, botToken: "fixture-bot", appToken: "fixture-app", signingSecret: nil))
        #expect(captured == .configureByob(platform: .slack, connectionID: nil, botToken: "fixture-bot", appToken: "fixture-app", signingSecret: nil))
    }
    /// A return scheme this build does not register cannot begin Slack or Discord sign-in (P12U-02). Telegram links by
    /// code and needs no return URL.
    @Test func unregisteredSchemeCannotBeginChannelOAuth() async {
        var invoked = false
        let model = SettingsBotChannelsModel(load: { .noComputer }, callbackScheme: "goat2-native-dev", run: { _ in
            invoked = true
            return .message("unexpected")
        }, acceptsScheme: { _ in false })
        #expect(!model.canConnect(.slack))
        #expect(!model.canConnect(.discord))
        #expect(model.canConnect(.telegram))
        await model.connect(.slack)
        #expect(!invoked)
    }
}

extension SettingsChannelActionsTests {
    @Test func oauthRejectsAmbiguousAndWrongRedirects() {
        #expect(throws: GoatCoreError.self) {
            _ = try SettingsChannelOAuthCallback.parse(URL(string: "goat2://oauth/callback?state=ok&state=bad&handoff=example")!, expectedScheme: "goat2", expectedState: "ok")
        }
        #expect(throws: GoatCoreError.self) {
            _ = try SettingsChannelOAuthCallback.parse(URL(string: "goat2://other/callback?state=ok&handoff=example")!, expectedScheme: "goat2", expectedState: "ok")
        }
    }
}

extension SettingsChannelActionsTests {
    @Test func previewRoutingIsMutable() async throws {
        let client = PreviewGoatCoreClient()
        let bindings = [SettingsBotChannelBinding(scopeID: "C12345678", botID: "bot")]
        _ = try await client.performBotChannelOperation(.updateRouting(platform: .slack, connectionID: "slack", bindings: bindings))
        guard case let .available(_, connections) = try await client.loadBotSettingsChannels() else {
            Issue.record("Expected preview channels")
            return
        }
        #expect(connections.first?.bindings == bindings)
    }
}

extension SettingsChannelActionsTests {
    @Test func previewLegacyToolOptionsAreMutable() async throws {
        let client = PreviewGoatCoreClient()
        let old = SettingsSlackToolOptIns(members: false, history: false, search: false, historyChannelIDs: [])
        let updated = SettingsSlackToolOptIns(members: true, history: false, search: true, historyChannelIDs: [])
        client.previewChannelSnapshot = .legacySlack(.ready(computer: "Studio", config: .init(connectionID: "slack", hasAppToken: true, hasBotToken: true, status: "connected", teamID: nil, botUserID: nil, authMode: "linked", runtimeMode: "full-access", linkedUsers: [], toolOptIns: old)))
        _ = try await client.performBotChannelOperation(.legacySetToolOptIns(connectionID: "slack", toolOptIns: updated))
        guard case let .legacySlack(.ready(_, config?)) = try await client.loadBotSettingsChannels() else {
            Issue.record("Expected legacy Slack preview")
            return
        }
        #expect(config.toolOptIns == updated)
    }
}

extension SettingsChannelActionsTests {
    @Test func failedRefreshDoesNotReportCustomBotSaveSuccess() async {
        let model = SettingsBotChannelsModel(load: { throw GoatCoreError.rpcFailure(message: "offline") }, run: { _ in .message("Saved") })
        let saved = await model.run(.configureByob(platform: .discord, connectionID: nil, botToken: "fixture", appToken: nil, signingSecret: nil))
        #expect(!saved)
        #expect(model.error != nil)
    }
}

extension SettingsChannelActionsTests {
    @Test func successfulOperationAppliesReturnedConnection() async {
        let original = SettingsBotChannelConnection(id: "team", platform: .slack, name: "Team", status: "error")
        let updated = SettingsBotChannelConnection(id: "team", platform: .slack, name: "Team", status: "connected")
        let model = SettingsBotChannelsModel(load: { .available(computer: "Studio", connections: [original]) }, run: { _ in .connection(updated) })
        await model.refresh()
        await model.run(.reconnect(platform: .slack, connectionID: "team"))
        guard case let .available(_, connections) = model.snapshot else { Issue.record("Expected available channels"); return }
        #expect(connections.first?.status == "connected")
    }
}

extension SettingsChannelActionsTests {
    @Test func oauthRejectsConflictingHandoffParameters() {
        let url = URL(string: "goat2://oauth/callback?state=fixture&handoff=one&code=two")!
        #expect(throws: GoatCoreError.self) {
            _ = try SettingsChannelOAuthCallback.parse(url, expectedScheme: "goat2", expectedState: "fixture")
        }
    }
}

extension SettingsChannelActionsTests {
    @Test func unconfiguredClientRejectsChannelMutations() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        await #expect(throws: GoatCoreError.self) {
            _ = try await client.performBotChannelOperation(.reconnect(platform: .slack, connectionID: "team"))
        }
    }
}

extension SettingsChannelActionsTests {
    @Test func oauthStateReferenceRequiresLongOriginalState() throws {
        let url = URL(string: "goat2://oauth/callback?state_ref=fixture&handoff=code")!
        let result = try SettingsChannelOAuthCallback.parse(url, expectedScheme: "goat2", expectedState: "0123456789abcdef", expectedStateRef: "fixture")
        #expect(result.state == "0123456789abcdef")
        #expect(throws: GoatCoreError.self) {
            _ = try SettingsChannelOAuthCallback.parse(url, expectedScheme: "goat2", expectedState: "short")
        }
    }
}

extension SettingsChannelActionsTests {
    @Test func legacySlackConfigurationPreservesAccessPolicyFields() {
        let options = SettingsSlackToolOptIns(members: false, history: false, search: false, historyChannelIDs: [])
        let config = SettingsLegacySlackConfiguration(connectionID: "slack", hasAppToken: true, hasBotToken: true, status: "connected", teamID: nil, botUserID: nil, authMode: "workspace", runtimeMode: "approval-required", linkedUsers: [], toolOptIns: options)
        #expect(config.authMode == "workspace")
        #expect(config.runtimeMode == "approval-required")
    }
}

extension SettingsChannelActionsTests {
    @Test func linkCodesRemainScopedToTheirConnections() async {
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { operation in
            if case let .issueLinkCode(_, id) = operation { return .linkCode(code: id, expiresAt: "soon", deepLinkURL: nil) }
            throw GoatCoreError.rpcFailure(message: "Unexpected")
        })
        await model.run(.issueLinkCode(platform: .slack, connectionID: "one"))
        await model.run(.issueLinkCode(platform: .discord, connectionID: "two"))
        #expect(model.linkCode(platform: .slack, connectionID: "one")?.code == "one")
        #expect(model.linkCode(platform: .discord, connectionID: "two")?.code == "two")
        #expect(model.linkCode(platform: .telegram, connectionID: "one")?.code == nil)
    }
}

extension SettingsChannelActionsTests {
    @Test func channelActionFeedbackDoesNotExposeCredentials() async {
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { _ in .message("bot_token=fixture-value") })
        await model.run(.testPing(platform: .slack, connectionID: "team"))
        #expect(model.actionFeedback?.contains("fixture-value") == false)
    }
}

extension SettingsChannelActionsTests {
    @Test func cancellingAuthenticationIsNotShownAsAnError() async {
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { _ in
            .oauthStart(url: URL(string: "https://example.invalid/authorize")!, state: "fixture-state", botHandle: nil)
        })
        model.setAuthorizationHandlers(authorize: { _ in throw SettingsChannelAuthorizationError.cancelled }, openTelegram: { _ in })
        await model.connect(.slack)
        #expect(model.actionError == nil)
        #expect(model.actionFeedback == "Connection was cancelled.")
    }
}

@MainActor
private final class ChannelActionTestGate {
    private var pending: CheckedContinuation<SettingsBotChannelOperationResult, Never>?
    private var ready: CheckedContinuation<Void, Never>?
    func hold() async -> SettingsBotChannelOperationResult {
        await withCheckedContinuation { continuation in
            pending = continuation
            ready?.resume()
            ready = nil
        }
    }
    func waitUntilHeld() async {
        if pending != nil { return }
        await withCheckedContinuation { ready = $0 }
    }
    func release(_ result: SettingsBotChannelOperationResult = .message("Done")) {
        pending?.resume(returning: result)
        pending = nil
    }
}

extension SettingsChannelActionsTests {
    @Test func independentConnectionsCanRunActionsConcurrently() async {
        let gate = ChannelActionTestGate()
        var sent: [SettingsBotChannelOperation] = []
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { operation in
            sent.append(operation)
            if case .testPing(.slack, "one") = operation { return await gate.hold() }
            return .message("Done")
        })
        let first = Task { await model.run(.testPing(platform: .slack, connectionID: "one")) }
        await gate.waitUntilHeld()
        let second = await model.run(.testPing(platform: .discord, connectionID: "two"))
        gate.release()
        _ = await first.value
        #expect(second)
        #expect(sent.count == 2)
    }
}

extension SettingsChannelActionsTests {
    @Test func duplicateActionsOnSameConnectionRemainBlocked() async {
        let gate = ChannelActionTestGate()
        var sent: [SettingsBotChannelOperation] = []
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { operation in
            sent.append(operation)
            return await gate.hold()
        })
        let first = Task { await model.run(.testPing(platform: .slack, connectionID: "one")) }
        await gate.waitUntilHeld()
        let second = await model.run(.reconnect(platform: .slack, connectionID: "one"))
        gate.release()
        _ = await first.value
        #expect(!second)
        #expect(sent.count == 1)
    }
}

extension SettingsChannelActionsTests {
    @Test func channelFeedbackStaysWithItsConnection() async {
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { operation in
            if case let .testPing(_, id) = operation { return .message("Done " + id) }
            throw GoatCoreError.rpcFailure(message: "Unexpected")
        })
        await model.run(.testPing(platform: .slack, connectionID: "one"))
        await model.run(.testPing(platform: .discord, connectionID: "two"))
        #expect(model.feedback(platform: .slack, connectionID: "one") == "Done one")
        #expect(model.feedback(platform: .discord, connectionID: "two") == "Done two")
    }
}

extension SettingsChannelActionsTests {
    @Test func channelFailureStaysWithItsConnection() async {
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { operation in
            if case .testPing(.slack, "one") = operation { throw GoatCoreError.rpcFailure(message: "rejected") }
            return .message("Done")
        })
        await model.run(.testPing(platform: .slack, connectionID: "one"))
        await model.run(.testPing(platform: .discord, connectionID: "two"))
        #expect(model.actionFailure(platform: .slack, connectionID: "one") != nil)
        #expect(model.actionFailure(platform: .discord, connectionID: "two") == nil)
    }
}

extension SettingsChannelActionsTests {
    @Test func telegramOnboardingOffersRefreshAfterOpening() async {
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { _ in
            .oauthStart(url: URL(string: "https://t.me/trygoat_ai_bot")!, state: "fixture", botHandle: "trygoat_ai_bot")
        })
        model.setAuthorizationHandlers(authorize: { _ in throw GoatCoreError.rpcFailure(message: "Unexpected") }, openTelegram: { _ in })
        await model.connect(.telegram)
        #expect(model.shouldRefreshAfterConnect(.telegram))
        #expect(!model.shouldRefreshAfterConnect(.slack))
    }
}


@MainActor
private final class ChannelSnapshotTestBox {
    var value: SettingsBotChannelsSnapshot
    init(_ value: SettingsBotChannelsSnapshot) { self.value = value }
}

extension SettingsChannelActionsTests {
    @Test func staleActionCannotUpdateAnotherComputerAfterRefresh() async {
        let gate = ChannelActionTestGate()
        let old = SettingsBotChannelConnection(id: "old", platform: .slack, name: "Old", status: "connected")
        let state = ChannelSnapshotTestBox(.available(computer: "Studio", connections: [old]))
        let model = SettingsBotChannelsModel(load: { state.value }, run: { _ in await gate.hold() })
        await model.refresh()
        let action = Task { await model.run(.reconnect(platform: .slack, connectionID: "old")) }
        await gate.waitUntilHeld()
        state.value = .available(computer: "Laptop", connections: [])
        await model.refresh()
        gate.release(.connection(old))
        _ = await action.value
        guard case let .available(computer, connections) = model.snapshot else {
            Issue.record("Expected the new computer")
            return
        }
        #expect(computer == "Laptop")
        #expect(connections.isEmpty)
        #expect(model.feedback(platform: .slack, connectionID: "old") == nil)
    }
}

@MainActor
private final class ChannelAuthorizationTestGate {
    private var pending: CheckedContinuation<URL, Never>?
    private var ready: CheckedContinuation<Void, Never>?
    func hold() async -> URL {
        await withCheckedContinuation { continuation in
            pending = continuation
            ready?.resume()
            ready = nil
        }
    }
    func waitUntilHeld() async {
        if pending != nil { return }
        await withCheckedContinuation { ready = $0 }
    }
    func release(_ url: URL) {
        pending?.resume(returning: url)
        pending = nil
    }
}

extension SettingsChannelActionsTests {
    @Test func oauthDoesNotCompleteAfterComputerRefresh() async {
        let gate = ChannelAuthorizationTestGate()
        var operations: [SettingsBotChannelOperation] = []
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { operation in
            operations.append(operation)
            return .oauthStart(url: URL(string: "https://example.invalid/authorize")!, state: "fixture-state-1234", botHandle: nil)
        })
        model.setAuthorizationHandlers(authorize: { _ in await gate.hold() }, openTelegram: { _ in })
        let connect = Task { await model.connect(.slack) }
        await gate.waitUntilHeld()
        await model.refresh()
        gate.release(URL(string: "goat2://oauth/callback?state=fixture-state-1234&handoff=fixture")!)
        await connect.value
        #expect(operations.count == 1)
        #expect(model.actionError == nil)
    }
}
