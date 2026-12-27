import Foundation
import Observation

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
    var homeStatus: String { homeStatusText(locale: GoatL10n.activeLocale) }
    func homeStatusText(locale: Locale) -> String {
        guard let snapshot, snapshot.resolutionKnown else { return GoatL10n.sourceText("Loading…", locale: locale) }
        guard let id = snapshot.homeID else { return GoatL10n.sourceText("Not chosen yet", locale: locale) }
        guard let target = snapshot.targets.first(where: { $0.id == id }) else {
            return GoatL10n.sourceText("Not connected (\(id.prefix(8)))", locale: locale)
        }
        return target.connected ? target.label : GoatL10n.sourceText("Waiting for \(target.label)", locale: locale)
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
        SettingsBotSentence.text(SettingsBotErrorFormatter.message(error, fallback: SettingsConnectorText.requestFailed.string()))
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
    @discardableResult
    func perform(_ action: SettingsConnectorAction) async -> Bool {
        guard !busy else { return false }
        if opensClosedGoogleApp(action) {
            refuseGoogleApp()
            return false
        }
        if case let .startOAuth(server, scheme, _) = action {
            guard canSignIn(server), scheme == callbackScheme, googleConsentAllows(server), await googleConsentIsRecorded(server) else { return false }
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
            if case let .startOAuth(server, _, _) = action {
                let address = try SettingsConnectorSignInAddress(url)
                if !offersGoogleApps, sendsGoogleData(server, address) {
                    refuseGoogleApp()
                    return false
                }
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
    /// Says why nothing happens. A question or an old notice about the app would only lead back here.
    func refuseGoogleApp() {
        signIn.sheet = nil
        dismissSignInNotice()
        error = ConnectAppsText.stateNotReleased.string()
    }
    /// Signing out, turning off and taking access away always work.
    private func opensClosedGoogleApp(_ action: SettingsConnectorAction) -> Bool {
        switch action {
        case .startOAuth(let id, _, _), .install(let id), .reconsent(let id, _): isClosedGoogleApp(id)
        case .decideApproval(let id, _, true): installsClosedGoogleApp(approvalID: id)
        default: false
        }
    }
    func send(_ action: SettingsConnectorAction) async throws -> URL? {
        guard let computerService, let selectedComputerID else { return try await performAction(action) }
        return try await computerService.performConnectorAction(environmentID: selectedComputerID, action)
    }
    /// Asks the computer on screen for a sign-in address, and opens nothing.
    func requestSignInAddress(_ connectorID: String) async -> Result<SettingsConnectorSignInAddress, SettingsConnectorRequestFailure> {
        switch await sendStep(startOAuth(connectorID)) {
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

    @discardableResult
    func submitCallbackURL(_ rawURL: String) async -> Bool {
        guard let callback = SettingsConnectorOAuthReturn.pastedCallbackURL(rawURL) else {
            error = SettingsConnectorL10n.invalidCallback(GoatL10n.activeLocale)
            return false
        }
        // The try it belongs to knows its app, and asks about Google data where that is needed.
        if signIn.notice?.attempt?.address.accepts(rawURL) == true {
            finishWithAddress()
            // The question about Google data is on screen, or the app is closed. The address waits.
            if signIn.attempt == nil { return false }
        }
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
        if !connector.enabled, isClosedGoogleApp(connector.id) { return refuseGoogleApp() }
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
