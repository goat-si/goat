import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings channel management")
struct SettingsChannelActionsTests {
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
    @Test func oauthRejectsConflictingHandoffParameters() {
        let url = URL(string: "goat2://oauth/callback?state=fixture&handoff=one&code=two")!
        #expect(throws: GoatCoreError.self) {
            _ = try SettingsChannelOAuthCallback.parse(url, expectedScheme: "goat2", expectedState: "fixture")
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
