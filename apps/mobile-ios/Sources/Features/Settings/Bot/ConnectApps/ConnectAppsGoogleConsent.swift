import CryptoKit
import Foundation

extension SettingsGoogleAITransfer {
    /// Names exactly what a person agrees to. Another AI, account, plan or policy has another key.
    /// It is kept on the phone, so it is a digest.
    var consentKey: String {
        let parts = [policy.rawValue] + (fingerprint.map { [$0] } ?? [providerID, accountID, planTier].map { $0 ?? "" })
        return SHA256.hash(data: Data(parts.joined(separator: "\n").utf8)).map { String(format: "%02x", $0) }.joined()
    }
    var needsConsent: Bool { policy == .personalPlan || policy == .commercial }
    var offersPaidKey: Bool { policy == .blocked && reason == "gemini_api_key_unverified_billing" && canAttestPaidKey && providerInstanceID != nil && fingerprint != nil }
}

/// Remembers which AI the person agreed to for each Google app, per computer. Agreeing covers one connection: once that
/// app was connected and is signed out, expired or removed, the next connect asks again.
@MainActor
final class ConnectAppsGoogleConsentStore {
    struct Record: Codable, Equatable {
        var wasConnected = false
        var agreed: Set<String> = []
    }

    static let shared = ConnectAppsGoogleConsentStore(defaults: .standard)
    /// A new version of the text needs a new key, so everyone is asked again.
    static let key = "connectApps.googleConsent.v2"
    private let defaults: UserDefaults

    init(defaults: UserDefaults) { self.defaults = defaults }

    private var records: [String: Record] {
        get { defaults.data(forKey: Self.key).flatMap { try? JSONDecoder().decode([String: Record].self, from: $0) } ?? [:] }
        set { defaults.set(try? JSONEncoder().encode(newValue), forKey: Self.key) }
    }

    private func name(_ computerID: String?, _ connectorID: String) -> String { (computerID ?? "") + "\n" + connectorID }

    func record(computerID: String?, connectorID: String) -> Record? { records[name(computerID, connectorID)] }

    /// Starts remembering an app, also when its AI needed no question.
    func track(computerID: String?, connectorID: String) {
        let name = name(computerID, connectorID)
        if records[name] == nil { records[name] = Record() }
    }

    /// `current` is what the app's bots use now. An older agreement to anything else ends.
    func grant(_ key: String, computerID: String?, connectorID: String, current: Set<String>) {
        let name = name(computerID, connectorID)
        var record = records[name] ?? Record()
        record.agreed = record.agreed.intersection(current).union([key])
        records[name] = record
    }

    func withdraw(computerID: String?, connectorID: String) { records[name(computerID, connectorID)] = nil }

    /// Compares what was agreed with what the computer has now.
    func reconcile(computerID: String?, connectors: [SettingsBotConnector]) {
        let prefix = name(computerID, "")
        var next = records
        for (name, record) in records where name.hasPrefix(prefix) {
            if connectors.first(where: { prefix + $0.id == name })?.isSignedIn == true {
                next[name]?.wasConnected = true
            } else if record.wasConnected {
                next[name] = nil
            }
        }
        if next != records { records = next }
    }
}

extension SettingsBotConnector {
    /// The computer holds a sign-in the app works with. The person may still have to allow its tools.
    var isSignedIn: Bool {
        ["connected", "needs_reconsent"].contains(onboardingState) && health != "needs_auth" && !isEveryAccountSignedOut
    }
    var isEveryAccountSignedOut: Bool { !accounts.isEmpty && signedOutAccounts.count == accounts.count }
    /// The accounts that ask for a sign-in. The first one gets it.
    var signedOutAccounts: [SettingsConnectorAccount] { accounts.filter(\.needsSignIn) }
}

extension SettingsBotConnectorsModel {
    enum ConsentDelivery: Equatable { case recorded, changed, failed(String?) }

    // MARK: What applies now

    /// Every AI that would get this app's data: those of the bots that may use it, else the computer's own answer.
    func googleTransfers(_ connectorID: String) -> [SettingsGoogleAITransfer] {
        guard case let .detailed(_, bots, _, _, _, catalog) = snapshot else { return [.unknown] }
        let usual = catalog.aiTransfer ?? .unknown, unlisted = catalog.aiTransferUnlistedBot ?? usual
        // Without the list of bots, any of them may use the app.
        let used = catalog.botsAreKnown
            ? bots.filter { ($0.connectorAccess[connectorID] ?? $0.defaultAccess) != .off }.map { catalog.aiTransferPerBot[$0.id] ?? unlisted }
            : [usual, unlisted] + catalog.aiTransferPerBot.sorted { $0.key < $1.key }.map(\.value)
        var seen: Set<String> = []
        return (used.isEmpty ? [usual] : used).filter { seen.insert($0.consentKey).inserted }
    }

    private func agreed(_ connectorID: String) -> Set<String> {
        signIn.consent.record(computerID: selectedComputerID, connectorID: connectorID)?.agreed ?? []
    }

    /// What the person still has to answer. A blocked AI stops the app only when no other AI would use it.
    func googleQuestion(_ connectorID: String) -> SettingsGoogleAITransfer? {
        let transfers = googleTransfers(connectorID), open = transfers.filter { $0.policy != .blocked }
        guard !open.isEmpty else { return transfers.first }
        let agreed = agreed(connectorID)
        return open.first { $0.needsConsent && !agreed.contains($0.consentKey) }
    }

    /// Connected apps whose AI is no longer the one the person agreed to on this phone.
    var googleAppsToConfirm: Set<String> {
        // Without the list of bots there is nothing sure to compare with.
        if case let .detailed(_, _, _, _, _, catalog) = snapshot, !catalog.botsAreKnown { return [] }
        return Set(connectors.filter {
            $0.isSignedIn && signIn.consent.record(computerID: selectedComputerID, connectorID: $0.id) != nil && googleQuestion($0.id) != nil
        }.map(\.id))
    }

    // MARK: Asking

    /// Google data needs the person's agreement before a sign-in opens. True when it may open now. Otherwise the question
    /// is on screen, and nothing has been sent to the computer.
    func googleConsentAllows(_ connectorID: String) -> Bool {
        isGoogle(connectorID) ? askForGoogleConsent(connectorID, signsIn: true) : true
    }

    /// The same check for a try that already has an address, also when Google hides behind another name.
    func googleConsentCovers(_ connectorID: String, _ address: SettingsConnectorSignInAddress) -> Bool {
        sendsGoogleData(connectorID, address) ? askForGoogleConsent(connectorID, signsIn: true) : true
    }

    func sendsGoogleData(_ connectorID: String, _ address: SettingsConnectorSignInAddress) -> Bool {
        isGoogle(connectorID) || ConnectAppsGoogle.isSignInPage(address.url)
    }

    /// False without an answer of the computer that says so.
    var offersGoogleApps: Bool {
        guard case let .detailed(_, _, _, _, _, catalog) = snapshot else { return false }
        return catalog.offersGoogleApps
    }

    func isClosedGoogleApp(_ connectorID: String) -> Bool { isGoogle(connectorID) && !offersGoogleApps }

    func installsClosedGoogleApp(approvalID: String) -> Bool {
        guard case let .detailed(_, _, _, approvals, _, _) = snapshot, let approval = approvals.first(where: { $0.id == approvalID }),
              case .install = approval.details else { return false }
        return isClosedGoogleApp(approval.connectorID)
    }

    private func isGoogle(_ connectorID: String) -> Bool {
        ConnectAppsGoogle.isWorkspaceApp(connectorID: connectorID, presetID: connectors.first { $0.id == connectorID }?.catalogPresetID)
    }

    @discardableResult
    func askForGoogleConsent(_ connectorID: String, signsIn: Bool) -> Bool {
        guard offersGoogleApps else {
            refuseGoogleApp()
            return false
        }
        guard let question = googleQuestion(connectorID) else { return true }
        signIn.guideError = nil
        signIn.sheet = .googleConsent(connectorID: connectorID, name: name(connectorID), transfer: question, signsIn: signsIn)
        return false
    }

    /// The only way consent is given: a tap on Agree under the question on screen, about the AI that question named.
    @discardableResult
    func agreeToGoogleConsent(_ connectorID: String, to transfer: SettingsGoogleAITransfer) async -> Bool {
        guard case .googleConsent(connectorID, _, transfer, let signsIn) = signIn.sheet, transfer.needsConsent else { return false }
        signIn.consent.grant(
            transfer.consentKey, computerID: selectedComputerID, connectorID: connectorID,
            current: Set(googleTransfers(connectorID).map(\.consentKey))
        )
        if signsIn {
            signIn.sheet = nil
            return await signIn(to: connectorID)
        }
        switch await deliverGoogleConsent(connectorID) {
        case .failed(let message):
            signIn.guideError = message ?? SettingsConnectorText.requestFailed.string()
            return false
        case .changed, .recorded:
            guard askForGoogleConsent(connectorID, signsIn: false) else { return false }
            signIn.sheet = nil
            return true
        }
    }

    // MARK: Telling the computer

    /// Runs right before a sign-in opens. False when the computer did not take the answer.
    func googleConsentIsRecorded(_ connectorID: String) async -> Bool {
        switch await deliverGoogleConsent(connectorID) {
        case .recorded: return true
        case .changed: return askForGoogleConsent(connectorID, signsIn: true)
        case .failed(let message):
            guard let message else { return false }
            dismissSignInNotice()
            signIn.activity[connectorID] = .failed
            signIn.notice = .init(kind: .failed, connectorID: connectorID, name: name(connectorID), message: message)
            return false
        }
    }

    /// Sends each agreement the computer named with a fingerprint. An older computer names none. When it refuses one, its
    /// answer now shows whether the AI changed in the meantime.
    private func deliverGoogleConsent(_ connectorID: String) async -> ConsentDelivery {
        let computerID = selectedComputerID, agreed = agreed(connectorID)
        guard !agreed.isEmpty || isGoogle(connectorID) else { return .recorded }
        signIn.consent.track(computerID: computerID, connectorID: connectorID)
        let shown = googleTransfers(connectorID)
        if !shown.contains(where: { $0.fingerprint != nil && agreed.contains($0.consentKey) }) {
            // No answer goes to the computer that it could refuse, so what it says now is read first.
            await refresh(preservingSnapshotOnFailure: true)
            guard computerID == selectedComputerID else { return .failed(nil) }
            if let error { return .failed(error) }
            return googleQuestion(connectorID) == nil ? .recorded : .changed
        }
        for transfer in googleTransfers(connectorID) where agreed.contains(transfer.consentKey) {
            guard let fingerprint = transfer.fingerprint else { continue }
            guard case .failure(let failure) = await sendStep(.recordGoogleConsent(connectorID: connectorID, fingerprint: fingerprint, consented: true)) else {
                guard computerID == selectedComputerID else { return .failed(nil) }
                continue
            }
            guard computerID == selectedComputerID, let message = failure.message else { return .failed(nil) }
            await refresh(preservingSnapshotOnFailure: true)
            guard computerID == selectedComputerID else { return .failed(nil) }
            return googleTransfers(connectorID).contains(transfer) ? .failed(message) : .changed
        }
        return .recorded
    }

    /// After a sign-out. The sign-in is gone already, so a computer that misses this gets no data either.
    func withdrawGoogleConsent(_ connectorID: String) async {
        let fingerprints = googleTransfers(connectorID).filter { agreed(connectorID).contains($0.consentKey) }.compactMap(\.fingerprint)
        signIn.consent.withdraw(computerID: selectedComputerID, connectorID: connectorID)
        for fingerprint in fingerprints {
            do { _ = try await send(.recordGoogleConsent(connectorID: connectorID, fingerprint: fingerprint, consented: false)) } catch {
                GoatCoreLog.warning("ConnectApps consent withdrawal was not recorded: \(SettingsBotConnectorsModel.hostRefusal(error))")
            }
        }
    }

    // MARK: A paid Gemini key, and a cancelled try

    /// A cancelled try is news for a moment. Then the app looks as it did before.
    func fadeCancelled(_ notice: SettingsConnectorSignInNotice, after pause: Duration = .seconds(8)) async {
        guard notice.kind == .cancelled, (try? await Task.sleep(for: pause)) != nil, signIn.notice == notice else { return }
        dismissSignInNotice()
    }

    /// Only the computer lifts the block. Its next answer leads to the usual question, never straight to a sign-in.
    @discardableResult
    func attestPaidGeminiKey(_ connectorID: String) async -> Bool {
        guard case let .googleConsent(connectorID, _, transfer, signsIn) = signIn.sheet, transfer.offersPaidKey,
              let instance = transfer.providerInstanceID, let fingerprint = transfer.fingerprint else { return false }
        let asked = signIn.sheet
        signIn.guideError = nil
        let answer = await sendStep(.attestPaidGeminiKey(providerInstanceID: instance, fingerprint: fingerprint))
        guard signIn.sheet == asked else { return false }
        await refresh(preservingSnapshotOnFailure: true)
        guard signIn.sheet == asked else { return false }
        if googleQuestion(connectorID) == transfer {
            if case .failure(let failure) = answer { signIn.guideError = failure.message }
            signIn.guideError = signIn.guideError ?? SettingsConnectorText.requestFailed.string()
            return false
        }
        guard askForGoogleConsent(connectorID, signsIn: signsIn) else {
            if case .success = answer { return true }
            return false
        }
        signIn.sheet = nil
        return signsIn ? await signIn(to: connectorID) : true
    }
}
