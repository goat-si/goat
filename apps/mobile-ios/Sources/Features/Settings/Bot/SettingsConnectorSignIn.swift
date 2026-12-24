import Foundation
import Observation

/// A sign-in address the computer returned, checked before anything opens it.
struct SettingsConnectorSignInAddress: Equatable {
    let url: URL
    let state: String
    /// Where the provider sends the browser afterwards: the computer's own 127.0.0.1, or a hosted https address.
    let returnURL: URL?

    init(_ url: URL?) throws {
        guard let url, url.scheme?.lowercased() == "https", url.host != nil, url.user == nil else {
            throw SettingsConnectorOAuthStartError.invalidAuthorizationURL
        }
        let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
        let states = items.filter { $0.name == "state" }
        guard states.count == 1, let state = states[0].value, !state.isEmpty else { throw SettingsConnectorOAuthStartError.missingState }
        self.url = url
        self.state = state
        returnURL = items.first { $0.name == "redirect_uri" }?.value.flatMap(URL.init(string:))
    }

    /// A pasted address counts only when it is the return of this very sign-in.
    func accepts(_ raw: String) -> Bool {
        guard let pasted = URLComponents(string: raw.trimmingCharacters(in: .whitespacesAndNewlines)),
              pasted.queryItems?.first(where: { $0.name == "state" })?.value == state else { return false }
        guard let returnURL, let expected = URLComponents(url: returnURL, resolvingAgainstBaseURL: false) else { return true }
        return pasted.scheme?.lowercased() == expected.scheme?.lowercased() && pasted.host?.lowercased() == expected.host?.lowercased()
            && pasted.port == expected.port && pasted.path == expected.path
    }

    /// 127.0.0.1 is the computer. A Simulator shares it, a phone does not.
    static func returnReachesThisDevice(_ returnURL: URL?) -> Bool {
        guard let host = returnURL?.host?.lowercased(), ["127.0.0.1", "localhost", "::1", "[::1]"].contains(host) else { return true }
        #if targetEnvironment(simulator)
        return true
        #else
        return false
        #endif
    }
}

/// One try to sign in. Answers are matched to it, so a late one never lands on another app or computer.
struct SettingsConnectorSignInAttempt: Identifiable, Equatable {
    let id = UUID()
    let connectorID: String
    let name: String
    let computerID: String?
    let address: SettingsConnectorSignInAddress
    /// The signed-out account this try is for. Nil when every account is signed in or none is known.
    let accountID: String?
    let wasSignedIn: Bool
    /// The person finishes it with a pasted address, because the last page cannot open on this phone.
    var isGuided = false
}

struct SettingsConnectorSignInNotice: Equatable {
    enum Kind: Equatable { case cancelled, failed }
    let kind: Kind
    let connectorID: String
    let name: String
    /// The computer's own words, already redacted.
    var message: String?
    /// True when an earlier sign-in still works.
    var keepsSignIn = false
    /// Still open at the provider, so a pasted address can finish it.
    var attempt: SettingsConnectorSignInAttempt?
}

enum SettingsConnectorSignInSheet: Identifiable, Equatable {
    /// `signsIn` is false when a connected app only needs its answer again.
    case googleConsent(connectorID: String, name: String, transfer: SettingsGoogleAITransfer, signsIn: Bool)
    /// A first sign-in worked, and the computer waits for the person to allow what the app may do.
    case allowTools(connectorID: String, name: String)
    case googleSetup(connectorID: String, name: String)
    case guide(SettingsConnectorSignInAttempt)

    var id: String {
        switch self {
        case .googleConsent(let id, _, _, _): "consent:" + id
        case .allowTools(let id, _): "allow:" + id
        case .googleSetup(let id, _): "setup:" + id
        case .guide(let attempt): "guide:" + attempt.id.uuidString
        }
    }
}

/// The state of connector sign-ins on one page.
@Observable @MainActor
final class SettingsConnectorSignInFlow {
    /// The in-app sign-in session. The page sets it. It throws SettingsChannelAuthorizationError.cancelled when closed.
    @ObservationIgnored var authorize: (@MainActor (URL) async throws -> URL)?
    @ObservationIgnored let reachesThisDevice: @MainActor (URL?) -> Bool
    @ObservationIgnored let consent: ConnectAppsGoogleConsentStore
    var attempt: SettingsConnectorSignInAttempt?
    var activity: [String: ConnectAppsActivity] = [:]
    var notice: SettingsConnectorSignInNotice?
    var sheet: SettingsConnectorSignInSheet?
    var guideError: String?

    init(
        reachesThisDevice: @escaping @MainActor (URL?) -> Bool = SettingsConnectorSignInAddress.returnReachesThisDevice,
        consent: ConnectAppsGoogleConsentStore = .shared
    ) {
        self.reachesThisDevice = reachesThisDevice
        self.consent = consent
    }

    /// Another computer is shown now. A running session still ends, and its answer is dropped.
    func showOtherComputer() {
        activity = [:]
        notice = nil
        sheet = nil
        guideError = nil
        if attempt?.isGuided == true { attempt = nil }
    }
}

extension SettingsBotConnectorsModel {
    enum SignInOutcome: Equatable { case ok, cancelled, failed(String?) }

    var connectors: [SettingsBotConnector] {
        switch snapshot {
        case .available(let connectors), .detailed(let connectors, _, _, _, _, _): connectors
        case .noComputer, nil: []
        }
    }

    /// False for an app the computer says nobody can connect yet.
    func canSignIn(_ connectorID: String) -> Bool {
        guard canStartOAuth, !isClosedGoogleApp(connectorID) else { return false }
        guard case let .detailed(_, _, _, _, _, catalog) = snapshot, let connector = connectors.first(where: { $0.id == connectorID }) else { return true }
        let entry = catalog.entries.first { $0.id == connector.catalogPresetID } ?? catalog.entries.first { $0.id == connectorID }
        return entry?.unavailableReason == nil
    }

    /// The tools of an app that wait for the person's yes.
    func toolsToAllow(_ connectorID: String) -> [String] {
        guard case let .detailed(_, _, _, _, _, catalog) = snapshot else { return [] }
        return catalog.reviewTools[connectorID] ?? []
    }

    var connectApps: ConnectAppsProjection {
        var input = ConnectAppsInput(connectors: connectors, activity: signIn.activity, appsToConfirm: googleAppsToConfirm)
        if case let .detailed(_, _, _, approvals, builtIns, catalog) = snapshot {
            input.approvals = approvals
            input.builtIns = builtIns
            input.catalog = catalog
        }
        input.opensChannels = canOpenBuiltIn(platform: "slack")
        input.opensSourceControl = canOpenBuiltIn(platform: "github")
        return .make(input)
    }

    private func isSignedIn(_ connectorID: String) -> Bool { connectors.first { $0.id == connectorID }?.isSignedIn == true }
    /// Other accounts of the app may still be signed out.
    private func isSignedIn(_ connectorID: String, accountID: String?) -> Bool {
        connectors.contains { $0.id == connectorID && $0.isSignedIn && !$0.signedOutAccounts.contains { $0.id == accountID } }
    }
    private func firstSignedOutAccount(_ connectorID: String) -> String? { connectors.first { $0.id == connectorID }?.signedOutAccounts.first?.id }
    func name(_ connectorID: String) -> String { connectors.first { $0.id == connectorID }?.displayName ?? connectorID }

    @discardableResult
    func signIn(to connectorID: String) async -> Bool {
        await perform(startOAuth(connectorID))
    }

    /// Signs in the first account that is signed out, else the default one.
    func startOAuth(_ connectorID: String) -> SettingsConnectorAction {
        let account = firstSignedOutAccount(connectorID)
        return .startOAuth(server: connectorID, mobileScheme: callbackScheme, accountID: account == "default" ? nil : account)
    }

    /// Runs one sign-in to its end and says whether the app is signed in afterwards.
    func runSignIn(_ connectorID: String) async -> Bool {
        if let running = signIn.attempt, !running.isGuided { return false }
        signIn.attempt = nil
        dismissSignInNotice()
        signIn.guideError = nil
        signIn.activity[connectorID] = .connecting
        let computerID = selectedComputerID
        let address: SettingsConnectorSignInAddress
        switch await requestSignInAddress(connectorID) {
        case .success(let value): address = value
        case .failure(let failure):
            guard computerID == selectedComputerID else { return false }
            signIn.activity[connectorID] = nil
            if let message = failure.message {
                signIn.activity[connectorID] = .failed
                signIn.notice = .init(kind: .failed, connectorID: connectorID, name: name(connectorID), message: message)
            }
            return false
        }
        guard computerID == selectedComputerID else { return false }
        guard googleConsentCovers(connectorID, address) else {
            signIn.activity[connectorID] = nil
            return false
        }
        let accountID = firstSignedOutAccount(connectorID)
        var attempt = SettingsConnectorSignInAttempt(
            connectorID: connectorID, name: name(connectorID), computerID: computerID, address: address, accountID: accountID,
            wasSignedIn: isSignedIn(connectorID, accountID: accountID)
        )
        guard let authorize = signIn.authorize, signIn.reachesThisDevice(address.returnURL) else {
            attempt.isGuided = true
            showGuide(attempt)
            return false
        }
        signIn.attempt = attempt
        let outcome: SignInOutcome
        do {
            let returned = try await authorize(address.url)
            outcome = switch SettingsConnectorOAuthReturn.parse(returned, scheme: callbackScheme, expectedState: address.state) {
            case "ok": .ok
            case "cancelled": .cancelled
            default: .failed(nil)
            }
        } catch SettingsChannelAuthorizationError.cancelled {
            outcome = .cancelled
        } catch {
            outcome = .failed(nil)
        }
        return await finishSignIn(attempt, outcome)
    }

    /// The computer finishes a sign-in before it sends the person back, so closing the page late can still have worked.
    /// What it says now decides.
    @discardableResult
    private func finishSignIn(_ attempt: SettingsConnectorSignInAttempt, _ outcome: SignInOutcome) async -> Bool {
        guard signIn.attempt?.id == attempt.id else { return false }
        signIn.attempt = nil
        guard attempt.computerID == selectedComputerID else { return false }
        await refresh(preservingSnapshotOnFailure: true)
        guard attempt.computerID == selectedComputerID else { return false }
        signIn.activity[attempt.connectorID] = nil
        let signedIn = isSignedIn(attempt.connectorID)
        if outcome == .ok || (isSignedIn(attempt.connectorID, accountID: attempt.accountID) && !attempt.wasSignedIn) {
            if let connector = connectors.first(where: { $0.id == attempt.connectorID }), connector.onboardingState == "needs_reconsent", connector.surfaceHash != nil {
                signIn.sheet = .allowTools(connectorID: connector.id, name: connector.displayName)
            }
            return signedIn
        }
        var message: String?
        if case .failed(let words) = outcome { message = words }
        signIn.activity[attempt.connectorID] = outcome == .cancelled ? .cancelled : .failed
        signIn.notice = SettingsConnectorSignInNotice(
            kind: outcome == .cancelled ? .cancelled : .failed, connectorID: attempt.connectorID, name: attempt.name,
            message: message, keepsSignIn: signedIn, attempt: attempt
        )
        return false
    }

    func dismissSignInNotice() {
        if let notice = signIn.notice { signIn.activity[notice.connectorID] = nil }
        signIn.notice = nil
    }

    /// The same step again: a sign-in, or adding the app when that is what failed.
    func retrySignIn() async {
        guard let notice = signIn.notice else { return }
        if let app = connectApps.apps.first(where: { $0.id == notice.connectorID }), app.action == .install {
            await install(app)
        } else {
            await signIn(to: notice.connectorID)
        }
    }

    // MARK: Finishing with a pasted address

    private func showGuide(_ attempt: SettingsConnectorSignInAttempt) {
        signIn.attempt = attempt
        signIn.activity[attempt.connectorID] = .connecting
        signIn.guideError = nil
        signIn.sheet = .guide(attempt)
    }

    /// After a cancelled or failed try: the provider's last page may show an address that finishes it.
    func finishWithAddress() {
        guard var attempt = signIn.notice?.attempt, signIn.attempt == nil else { return }
        attempt.isGuided = true
        dismissSignInNotice()
        guard attempt.computerID == selectedComputerID, googleConsentCovers(attempt.connectorID, attempt.address) else { return }
        showGuide(attempt)
    }

    /// The AI can change while the guide is open, so Google data is checked against what the computer says now. After a
    /// change this try ends, and the question about the new AI takes its place.
    private func guideMayGoOn(_ attempt: SettingsConnectorSignInAttempt) async -> Bool {
        if sendsGoogleData(attempt.connectorID, attempt.address) {
            await refresh(preservingSnapshotOnFailure: true)
            guard signIn.attempt?.id == attempt.id, attempt.computerID == selectedComputerID else { return false }
            if let error {
                signIn.guideError = error
                return false
            }
        }
        if googleConsentCovers(attempt.connectorID, attempt.address) { return true }
        signIn.attempt = nil
        signIn.activity[attempt.connectorID] = nil
        return false
    }

    func openGuidePage() async {
        guard let attempt = signIn.attempt, attempt.isGuided, await guideMayGoOn(attempt) else { return }
        do { try await openInBrowser(attempt.address.url) } catch { signIn.guideError = Self.hostRefusal(error) }
    }

    /// Sends the address only when it belongs to this sign-in on the computer on screen.
    @discardableResult
    func submitGuideAddress(_ raw: String) async -> Bool {
        guard let attempt = signIn.attempt, attempt.isGuided, attempt.computerID == selectedComputerID else { return false }
        guard let pasted = SettingsConnectorOAuthReturn.pastedCallbackURL(raw), attempt.address.accepts(raw) else {
            signIn.guideError = ConnectAppsText.guideWrongAddress.string()
            return false
        }
        guard await guideMayGoOn(attempt) else { return false }
        signIn.guideError = nil
        let sent = await sendStep(.completeOAuthCallback(callbackURL: pasted.url))
        guard signIn.attempt?.id == attempt.id else { return false }
        if pasted.hasProviderError {
            signIn.sheet = nil
            return await finishSignIn(attempt, pasted.isDenied ? .cancelled : .failed(nil))
        }
        if case .failure(let failure) = sent {
            signIn.guideError = failure.message ?? SettingsConnectorText.requestFailed.string()
            return false
        }
        signIn.sheet = nil
        return await finishSignIn(attempt, .ok)
    }

    /// The browser came back through the app's own link. False when no guided sign-in waits for it.
    func finishGuide(returning url: URL) async -> Bool {
        guard let attempt = signIn.attempt, attempt.isGuided,
              let result = SettingsConnectorOAuthReturn.parse(url, scheme: callbackScheme, expectedState: attempt.address.state) else { return false }
        signIn.sheet = nil
        await finishSignIn(attempt, result == "ok" ? .ok : result == "cancelled" ? .cancelled : .failed(nil))
        return true
    }

    /// Closing a sheet by any means. Closing the Google question is a no, and closing the guide ends its sign-in.
    func closeSignInSheet() async {
        let closed = signIn.sheet
        signIn.sheet = nil
        signIn.guideError = nil
        if case .guide(let attempt) = closed { await finishSignIn(attempt, .cancelled) }
    }

    /// Allows exactly the tools the computer showed. False keeps the sheet open with the reason.
    @discardableResult
    func allowTools(_ connectorID: String) async -> Bool {
        guard let hash = connectors.first(where: { $0.id == connectorID })?.surfaceHash,
              await perform(.reconsent(id: connectorID, expectedSurfaceHash: hash)) else { return false }
        if case .allowTools(connectorID, _) = signIn.sheet { signIn.sheet = nil }
        return true
    }

    // MARK: Google client and install

    func showGoogleSetup(_ connectorID: String) {
        guard !isClosedGoogleApp(connectorID) else { return refuseGoogleApp() }
        signIn.sheet = .googleSetup(connectorID: connectorID, name: name(connectorID))
    }

    /// Closes the Google steps only when they are still what is on screen.
    func closeGoogleSetup(_ connectorID: String) {
        if case .googleSetup(connectorID, _) = signIn.sheet { signIn.sheet = nil }
    }

    /// Saves the client on the computer, the ID first. False keeps the sheet open, and saving again is safe.
    func saveGoogleClient(_ connectorID: String, clientID: String, secret: String) async -> Bool {
        guard !isClosedGoogleApp(connectorID) else {
            refuseGoogleApp()
            return false
        }
        let id = clientID.trimmingCharacters(in: .whitespacesAndNewlines), secret = secret.trimmingCharacters(in: .whitespacesAndNewlines)
        guard ConnectAppsGoogle.isClientID(id), !secret.isEmpty,
              await perform(.saveSecret(connectorID: connectorID, slotName: "oauth_client_id", value: id)) else { return false }
        return await perform(.saveSecret(connectorID: connectorID, slotName: "oauth_client_secret", value: secret))
    }

    /// Adds a catalog app and goes straight on to its sign-in, or to the Google steps.
    func install(_ app: ConnectApp) async {
        guard app.action == .install, !busy else { return }
        dismissSignInNotice()
        signIn.activity[app.id] = .connecting
        let added = await perform(.install(presetID: app.id))
        signIn.activity[app.id] = nil
        guard added, let connector = connectors.first(where: { $0.catalogPresetID == app.id || $0.id == app.id }) else {
            signIn.activity[app.id] = .failed
            signIn.notice = .init(kind: .failed, connectorID: app.id, name: app.name, message: error)
            return
        }
        if app.signInMode == .ownClient { showGoogleSetup(connector.id) } else { await signIn(to: connector.id) }
    }
}

struct SettingsConnectorRequestFailure: Error {
    /// Nil when a newer page state replaced the request, so there is nothing to tell.
    let message: String?
}
