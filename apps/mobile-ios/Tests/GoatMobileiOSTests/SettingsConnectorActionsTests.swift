import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings connector actions")
struct SettingsConnectorActionsTests {
    @Test func channelsOpenOnlyWhereTheirPageExists() {
        var opened: [SettingsRouteRequest] = []
        let closed = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { opened.append($0) })
        #expect(!closed.canOpenChannels)
        closed.openChannels()
        #expect(opened.isEmpty)
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { $0 == .settingsChannels }, onOpen: { opened.append($0) })
        #expect(model.canOpenChannels)
        model.openChannels()
        #expect(opened == [SettingsRouteRequest(.settingsChannels)])
    }

    @Test func approvalForwardsHashAndDecision() async {
        var actions: [SettingsConnectorAction] = []
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in }, perform: { action in
            actions.append(action)
            return nil
        })
        await model.perform(.decideApproval(id: "approval", hash: "hash", approve: false))
        #expect(actions == [.decideApproval(id: "approval", hash: "hash", approve: false)])
    }
}

extension SettingsConnectorActionsTests {
    @Test func operationFailureIsVisible() async {
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in }, perform: { _ in
            throw GoatCoreError.rpcFailure(message: "No response")
        })
        await model.perform(.revokeGrant(id: "grant"))
        #expect(model.error != nil)
        #expect(!model.busy)
    }
}

extension SettingsConnectorActionsTests {
    @Test func oauthOpensOnlySecureAuthorizationURLs() async {
        var opened: [URL] = []
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in }, perform: { _ in
            URL(string: "http://example.com/authorize")
        }, openURL: { opened.append($0) })
        await model.perform(.startOAuth(server: "mail", mobileScheme: "goat2"))
        #expect(opened.isEmpty)
        #expect(model.error != nil)
    }
}

extension SettingsConnectorActionsTests {
    @Test func previewChangesBotAccessAndConnectorEnabledState() async throws {
        let client = PreviewGoatCoreClient()
        try await client.setBotSettingsConnectorEnabled(id: "mail", enabled: false)
        _ = try await client.performSettingsConnectorAction(.setBotAccess(botID: "bot", connectorID: "mail", access: .readOnly))
        guard case let .detailed(connectors, bots, _, _, _, _) = try await client.loadBotSettingsConnectors() else {
            Issue.record("Expected preview connector details")
            return
        }
        #expect(connectors.first?.enabled == false)
        #expect(bots.first?.connectorAccess["mail"] == .readOnly)
    }

    @Test func unconfiguredClientRejectsConnectorActions() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        await #expect(throws: GoatCoreError.self) {
            _ = try await client.performSettingsConnectorAction(.revokeGrant(id: "grant"))
        }
    }
}

extension SettingsConnectorActionsTests {
    @Test func callbackRejectsRawCredentialsAndRefreshesOnValidReturn() async {
        var refreshes = 0
        let model = SettingsBotConnectorsModel(load: { refreshes += 1; return .noComputer }, canOpen: { _ in false }, onOpen: { _ in }, perform: { _ in URL(string: "https://example.invalid/authorize?state=fixture")! }, openURL: { _ in })
        _ = await model.perform(.startOAuth(server: "mail", mobileScheme: "goat2"))
        #expect(refreshes == 1)
        await model.handleOAuthReturn(URL(string: "goat2://oauth/connector-callback?state=fixture&code=fixture")!)
        await model.handleOAuthReturn(URL(string: "goat2://oauth/connector-callback?state=foreign&result=error")!)
        #expect(refreshes == 1)
        await model.handleOAuthReturn(URL(string: "goat2://oauth/connector-callback?state=fixture&result=error")!)
        #expect(refreshes == 2)
        #expect(model.error != nil)
        await model.handleOAuthReturn(URL(string: "goat2://oauth/connector-callback?state=fixture&result=ok")!)
        #expect(refreshes == 2)
    }
}

extension SettingsConnectorActionsTests {
    @Test func approvalOriginUsesBotNameOrThread() {
        let botOrigin = SettingsConnectorApprovalOrigin(threadID: "thread", botName: "Helper", role: nil, depth: 1)
        let threadOrigin = SettingsConnectorApprovalOrigin(threadID: "thread", botName: nil, role: nil, depth: 0)
        #expect(botOrigin.displayText == "Requested by Helper (subagent)")
        #expect(threadOrigin.displayText == "Requested from thread thread")
    }
}

extension SettingsConnectorActionsTests {
    @Test func failedRefreshDoesNotReportMutationSuccess() async {
        let model = SettingsBotConnectorsModel(load: { throw GoatCoreError.rpcFailure(message: "offline") }, canOpen: { _ in false }, onOpen: { _ in }, perform: { _ in nil })
        let succeeded = await model.perform(.saveSecret(connectorID: "mail", slotName: "slot", value: "fixture"))
        #expect(!succeeded)
        #expect(model.error != nil)
    }
}

extension SettingsConnectorActionsTests {
    @Test func lockedCutoverRejectsConnectorMutation() async {
        let provider = FakeProtectedDataProvider(available: false)
        let protectedData = ProtectedDataGate(provider: provider)
        let reader = LegacyExpoSecureStoreReader(accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup, backend: InMemoryKeychainBackend(), protectedDataGate: protectedData)
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData))
        let client = CutoverGatedGoatCoreClient(underlying: PreviewGoatCoreClient(), cutoverGate: gate)
        do {
            _ = try await client.performSettingsConnectorAction(.setBotAccess(botID: "bot", connectorID: "mail", access: .off))
            Issue.record("Locked cutover must block connector mutations")
        } catch {
            #expect(error.localizedDescription.contains("Unlock your iPhone"))
        }
    }
}

extension SettingsConnectorActionsTests {
    @Test func grantsScopesAndConsentCarryTheirIdentifiers() async {
        var sent: [SettingsConnectorAction] = []
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in }, perform: { action in sent.append(action); return nil })
        let expected: [SettingsConnectorAction] = [
            .reconsent(id: "mail", expectedSurfaceHash: "surface"),
            .setBotAccess(botID: "bot", connectorID: "mail", access: .readOnly),
            .revokeGrant(id: "grant"),
            .revokeOAuth(server: "mail"),
        ]
        for action in expected { await model.perform(action) }
        #expect(sent == expected)
    }
    @Test func validOAuthURLIsOpenedInSystemBrowser() async {
        var opened: [URL] = []
        let expected = URL(string: "https://example.invalid/authorize?state=fixture")!
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in }, perform: { _ in expected }, openURL: { opened.append($0) })
        await model.perform(.startOAuth(server: "mail", mobileScheme: "goat2"))
        #expect(opened == [expected])
        #expect(model.error == nil)
    }
}

extension SettingsConnectorActionsTests {
    /// P12U-02: a scheme this build does not register cannot start sign-in (the rule used to be a fixed RN list).
    @Test func unregisteredSchemeCannotStartConnectorOAuth() async {
        var invoked = false
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in }, callbackScheme: "goat2-native-dev", perform: { _ in invoked = true; return nil },
                                               acceptsScheme: { GoatDeepLink.acceptsScheme($0, registered: ["goat2-native"]) })
        #expect(!model.canStartOAuth)
        await model.perform(.startOAuth(server: "mail", mobileScheme: "goat2-native-dev"))
        #expect(!invoked)
    }
}

extension SettingsConnectorActionsTests {
    @Test func actionErrorKeepsLoadedConnectorListVisible() async {
        let connector = SettingsBotConnector(id: "mail", displayName: "Mail", enabled: true, onboardingState: "connected", health: "ok")
        let model = SettingsBotConnectorsModel(load: { .available(connectors: [connector]) }, canOpen: { _ in false }, onOpen: { _ in }, perform: { _ in throw GoatCoreError.rpcFailure(message: "rejected") })
        await model.refresh()
        await model.perform(.revokeGrant(id: "grant"))
        #expect(model.error != nil)
        #expect(model.showsLoadedContent)
    }
}

extension SettingsConnectorActionsTests {
    @Test func previewReconsentRequiresMatchingSurfaceHash() async throws {
        let client = PreviewGoatCoreClient()
        client.previewConnectors = [.init(id: "mail", displayName: "Mail", enabled: true, onboardingState: "needs_reconsent", health: "degraded", healthDetail: "Changed", oauthSupported: true, surfaceHash: "fixture-hash")]
        await #expect(throws: GoatCoreError.self) {
            _ = try await client.performSettingsConnectorAction(.reconsent(id: "mail", expectedSurfaceHash: "wrong"))
        }
        _ = try await client.performSettingsConnectorAction(.reconsent(id: "mail", expectedSurfaceHash: "fixture-hash"))
        guard case let .detailed(connectors, _, _, _, _, _) = try await client.loadBotSettingsConnectors() else {
            Issue.record("Expected preview connectors")
            return
        }
        #expect(connectors.first?.onboardingState == "connected")
        #expect(connectors.first?.health == "healthy")
        #expect(connectors.first?.healthDetail == nil)
    }
}

extension SettingsConnectorActionsTests {
    @Test func previewCannotEnablePendingApproval() async {
        let client = PreviewGoatCoreClient()
        client.previewConnectors = [.init(id: "mail", displayName: "Mail", enabled: false, onboardingState: "pending_approval", health: "ok")]
        await #expect(throws: GoatCoreError.self) {
            try await client.setBotSettingsConnectorEnabled(id: "mail", enabled: true)
        }
    }
}

extension SettingsConnectorActionsTests {
    @Test func previewSignOutChangesConnectorToNeedsAuthentication() async throws {
        let client = PreviewGoatCoreClient()
        _ = try await client.performSettingsConnectorAction(.revokeOAuth(server: "mail"))
        guard case let .detailed(connectors, _, _, _, _, _) = try await client.loadBotSettingsConnectors() else {
            Issue.record("Expected preview connectors")
            return
        }
        #expect(connectors.first?.onboardingState == "needs_auth")
        #expect(connectors.first?.health == "needs_auth")
    }
}

@MainActor
private final class ConnectorActionTestGate {
    private var pending: CheckedContinuation<URL?, any Error>?
    private var ready: CheckedContinuation<Void, Never>?
    func hold() async throws -> URL? {
        try await withCheckedThrowingContinuation { continuation in
            pending = continuation
            ready?.resume()
            ready = nil
        }
    }
    func waitUntilHeld() async {
        if pending != nil { return }
        await withCheckedContinuation { ready = $0 }
    }
    func fail() {
        pending?.resume(throwing: GoatCoreError.rpcFailure(message: "Old computer failed"))
        pending = nil
    }
}

@MainActor
private final class ConnectorSnapshotTestBox {
    var value: SettingsBotConnectorsSnapshot
    init(_ value: SettingsBotConnectorsSnapshot) { self.value = value }
}

extension SettingsConnectorActionsTests {
    @Test func staleActionFailureCannotAppearOnRefreshedComputer() async {
        let gate = ConnectorActionTestGate()
        let state = ConnectorSnapshotTestBox(.available(connectors: []))
        let model = SettingsBotConnectorsModel(load: { state.value }, canOpen: { _ in false }, onOpen: { _ in }, perform: { _ in try await gate.hold() })
        await model.refresh()
        let action = Task { await model.perform(.revokeGrant(id: "old-grant")) }
        await gate.waitUntilHeld()
        state.value = .noComputer
        await model.refresh()
        gate.fail()
        _ = await action.value
        #expect(model.error == nil)
        #expect(model.snapshot == .noComputer)
    }
}
