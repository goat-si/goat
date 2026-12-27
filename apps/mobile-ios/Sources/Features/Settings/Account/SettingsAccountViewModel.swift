import Foundation
import Observation

public struct SettingsWebSessionRow: Identifiable, Equatable, Sendable {
    public var id: String
    public var origin: String
    public var detail: String
    public var timeLabel: String
    public var revokeLabel: String
    public var revokeAccessibility: String
    public init(id: String, origin: String, detail: String, timeLabel: String, revokeLabel: String, revokeAccessibility: String) {
        self.id = id
        self.origin = origin
        self.detail = detail
        self.timeLabel = timeLabel
        self.revokeLabel = revokeLabel
        self.revokeAccessibility = revokeAccessibility
    }
}

public struct SettingsWebSessionLiveAlert: Equatable, Sendable {
    public var sessionID: String
    public var origin: String
    public var detail: String?

    public init(sessionID: String, origin: String, detail: String? = nil) {
        self.sessionID = sessionID
        self.origin = origin
        self.detail = detail
    }
}

public struct SettingsWebSessionsPresentation: Equatable, Sendable {
    public var intro: String
    public var empty: String?
    public var error: String?
    public var notice: String?
    public var pendingNotice: String?
    public var liveAlert: SettingsWebSessionLiveAlert?
    public var showsRevokeAll: Bool
    public var revokeAllLabel: String
    public var rows: [SettingsWebSessionRow]
    /// The Revoke all question on screen.
    public var confirm: SettingsConfirm?
    public init(intro: String, empty: String?, error: String?, notice: String?, pendingNotice: String?, liveAlert: SettingsWebSessionLiveAlert? = nil, showsRevokeAll: Bool, revokeAllLabel: String, rows: [SettingsWebSessionRow]) {
        self.intro = intro
        self.empty = empty
        self.error = error
        self.notice = notice
        self.pendingNotice = pendingNotice
        self.liveAlert = liveAlert
        self.showsRevokeAll = showsRevokeAll
        self.revokeAllLabel = revokeAllLabel
        self.rows = rows
    }
}

public struct SettingsMeshDeviceRow: Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var detail: String
    public var revokeLabel: String
    public init(id: String, name: String, detail: String, revokeLabel: String) {
        self.id = id
        self.name = name
        self.detail = detail
        self.revokeLabel = revokeLabel
    }
}

public struct SettingsMeshDevicesPresentation: Equatable, Sendable {
    public var intro: String
    public var empty: String?
    public var error: String?
    public var notice: String?
    public var rows: [SettingsMeshDeviceRow]
    public var confirm: SettingsConfirm?
    public init(intro: String, empty: String?, error: String?, notice: String?, rows: [SettingsMeshDeviceRow], confirm: SettingsConfirm?) {
        self.intro = intro
        self.empty = empty
        self.error = error
        self.notice = notice
        self.rows = rows
        self.confirm = confirm
    }
}

/// Account page (SettingsAccountRouteScreen.tsx:150-554). A nil service hides every host section.
@Observable
@MainActor
public final class SettingsAccountViewModel {
    public private(set) var phase: SettingsAccountPhase = .checking
    /// Built when it is read, so it follows a change of language.
    public var signOutPrompt: SettingsConfirm? { signOutPromptName.map { makeSignOutPrompt($0) } }
    public var unbindPrompt: SettingsConfirm? { asksToUnbind ? makeUnbindPrompt() : nil }
    public private(set) var webSessions: SettingsWebSessionsPresentation?
    public private(set) var meshDevices: SettingsMeshDevicesPresentation?
    public private(set) var revealedAccountID = false
    public private(set) var copiedAccountID = false
    public private(set) var actionError: String?
    /// What the Delete account page recorded for this computer (`SettingsAccountDeletionStore`).
    public var deletedNotice: SettingsAccountDeletedNotice? { deletionStore.notice(for: deletionKey) }
    public var recordedDeletionSteps: [SettingsAccountStep] { deletionStore.progress(for: deletionKey).steps }
    public var recordedDeletionInFlight: Bool { deletionStore.progress(for: deletionKey).inFlight }
    public var recordedDeletionError: String? { deletionStore.progress(for: deletionKey).error }
    private var deletionKey: String { machine?.id ?? "" }

    @ObservationIgnored private let machine: SettingsMachineRecord?
    @ObservationIgnored private let service: (any SettingsAccountServing)?
    @ObservationIgnored private let deletionStore: SettingsAccountDeletionStore
    @ObservationIgnored private let copier: any SettingsTextCopying
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    @ObservationIgnored private let now: @MainActor () -> Date
    /// Whether a route's page exists; a row whose page cannot open is not drawn (Delete account).
    @ObservationIgnored private let canOpen: @MainActor (SettingsRouteName) -> Bool
    @ObservationIgnored private let notificationCenter: NotificationCenter
    @ObservationIgnored private let openURL: @MainActor (URL) async -> Bool
    @ObservationIgnored nonisolated(unsafe) private var tempWebAlertObserver: (any NSObjectProtocol)?

    /// The name in the open sign-out prompt, empty for an account without one. Nil while no prompt is open.
    private var signOutPromptName: String?
    private var asksToUnbind = false
    private var status: SettingsAccountStatus?
    private var copiedResetTask: Task<Void, Never>?
    private var webAlertReloadTask: Task<Void, Never>?
    private var isLoading = false
    private var busy: Busy?
    private var webState = SettingsWebSessionsState()
    private var webError: String?
    private var webNotice: String?
    private var liveWebAlert: SettingsWebSessionLiveAlert?
    private var revokingSessionID: String?
    private var revokingAll = false
    private var devices: [SettingsMeshDevice] = []
    private var meshError: String?
    private var revokedDeviceName: String?
    private var revokingDeviceID: String?

    private enum Busy: Equatable { case logout, unbind }

    public init(
        machine: SettingsMachineRecord?,
        service: (any SettingsAccountServing)?,
        copier: any SettingsTextCopying,
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void,
        now: @escaping @MainActor () -> Date = { Date() },
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in true },
        notificationCenter: NotificationCenter = .default,
        deletionStore: SettingsAccountDeletionStore? = nil,
        openURL: @escaping @MainActor (URL) async -> Bool = SettingsExternalURL.open
    ) {
        self.openURL = openURL
        self.deletionStore = deletionStore ?? SettingsAccountDeletionStore()
        self.canOpen = canOpen
        self.machine = machine
        self.service = service
        self.copier = copier
        self.onOpen = onOpen
        self.now = now
        self.notificationCenter = notificationCenter
        attachTemporaryWebSessionAlertObserver()
    }

    deinit {
        if let observer = tempWebAlertObserver {
            notificationCenter.removeObserver(observer)
        }
    }

    private func attachTemporaryWebSessionAlertObserver() {
        guard tempWebAlertObserver == nil else { return }
        tempWebAlertObserver = notificationCenter.addObserver(
            forName: .goatLiveTemporaryWebSessionAlert,
            object: nil,
            queue: nil
        ) { [weak self] notification in
            guard let alert = notification.userInfo?["alert"] as? HostTemporaryWebSessionAlertEvent else { return }
            Task { @MainActor [weak self] in
                self?.handleTemporaryWebSessionAlert(alert)
            }
        }
    }

    private func handleTemporaryWebSessionAlert(_ alert: HostTemporaryWebSessionAlertEvent) {
        guard let machine else { return }
        if !alert.environmentID.isEmpty && alert.environmentID != machine.id {
            return
        }
        let detailText = [alert.browserLabel, alert.ipRegion]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: " · ")
        liveWebAlert = SettingsWebSessionLiveAlert(
            sessionID: alert.sessionID,
            origin: alert.origin,
            detail: detailText.isEmpty ? nil : detailText
        )
        if webSessions != nil {
            publishSideData()
        }
        guard let service, status?.authenticated == true, status?.account != nil else { return }
        let machineID = machine.id
        webAlertReloadTask?.cancel()
        webAlertReloadTask = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                self.webState = try await service.loadWebSessions(machineID: machineID)
                self.webError = nil
            } catch is CancellationError {
                return
            } catch {
                self.webError = SettingsHostErrorText.message(error, fallback: "Could not load active web sessions.")
            }
            self.publishSideData()
        }
    }

    public func load() async { await reload(initial: true) }
    public func refresh() async { await reload(initial: false) }
    public func retry() async { await reload(initial: status == nil) }

    public var emptyTitle: String { SettingsAccountCopy.emptyTitle }
    public var emptyDetail: String { SettingsAccountCopy.emptyDetail }
    public var emptyAction: String { SettingsAccountCopy.emptyAction }
    public var statusLabel: String? { phase == .checking ? SettingsAccountCopy.checking : nil }
    public var retryTitle: String { SettingsAccountCopy.retry }
    public var errorMessage: String? { if case .failed(let message) = phase { return message }; return nil }
    public var refreshDisabled: Bool { isLoading || busy != nil }
    public var notSignedInTitle: String { SettingsAccountCopy.notSignedIn }
    public var sessionSignOutLabel: String { busy == .logout ? SettingsAccountCopy.signingOut : SettingsAccountCopy.signOut }

    public var showsProfile: Bool { phase == .ready && status?.authenticated == true && status?.account != nil }
    public var profileName: String { status?.account?.displayName ?? "" }
    public var profileInitial: String {
        let source = profileName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? (profileEmail ?? "")
            : profileName
        return source.trimmingCharacters(in: .whitespacesAndNewlines).first.map { String($0).uppercased() } ?? "G"
    }
    public var profileEmail: String? { status?.account?.email }
    public var displayedAccountID: String {
        guard let id = status?.account?.accountID else { return "" }
        return revealedAccountID ? id : SettingsAccountIDMask.mask(id)
    }
    public var accountIDToggleLabel: String { revealedAccountID ? SettingsAccountCopy.hideID : SettingsAccountCopy.showID }
    public var providerLabel: String { SettingsAccountLabels.provider(status?.account?.provider ?? "") }
    public var tierLabel: String? { status?.earlyAccessTier.map(SettingsAccountLabels.tier) }
    public var isMeshBound: Bool { status?.meshBound == true }
    public var meshBindingLabel: String { isMeshBound ? SettingsAccountCopy.bound : SettingsAccountCopy.notBound }
    public var machineLabel: String { machine?.label ?? "" }

    public var showsPendingDeletion: Bool {
        phase == .ready && isDeletionUnderway
    }
    /// Also while its computer cannot be reached.
    private var isDeletionUnderway: Bool {
        status?.deletionPending == true || status?.pendingDeletionInFlight == true || recordedDeletionInFlight
    }
    public var pendingDeletionEmail: String? {
        guard let email = status?.pendingDeletionEmail?.trimmingCharacters(in: .whitespacesAndNewlines), !email.isEmpty else {
            return nil
        }
        return email
    }
    public var pendingDeletionMaskedAccountID: String? {
        guard let id = status?.pendingDeletionAccountID?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty else {
            return nil
        }
        return SettingsAccountIDMask.mask(id)
    }
    public var pendingDeletionIdentity: String? {
        if let email = pendingDeletionEmail { return email }
        if let masked = pendingDeletionMaskedAccountID { return masked }
        return nil
    }
    public var pendingDeletionInFlight: Bool {
        recordedDeletionInFlight || status?.pendingDeletionInFlight == true
    }
    public var pendingDeletionSteps: [SettingsAccountStep] {
        if !recordedDeletionSteps.isEmpty { return recordedDeletionSteps }
        return status?.pendingDeletionSteps ?? []
    }
    public var pendingDeletionError: String? {
        recordedDeletionError ?? status?.pendingDeletionError
    }
    public var showsRelayCard: Bool {
        showsProfile && (tierLabel != nil || status?.billingPlanName != nil || status?.billingStatus != nil)
    }
    public var subscriptionPlanLabel: String {
        if let billing = status?.billingPlanName?.trimmingCharacters(in: .whitespacesAndNewlines), !billing.isEmpty {
            switch billing.lowercased() {
            case "ultra", "pro", "free", "waitlist":
                return SettingsAccountLabels.tier(billing)
            default:
                return billing
            }
        }
        if let tier = tierLabel { return tier }
        return GoatL10n.sourceText("Free")
    }
    public var activeRunsCount: Int {
        max(0, status?.activeRunsCount ?? 0)
    }
    public var showsNotSignedIn: Bool {
        phase == .ready && status != nil && status?.authenticated != true && !showsPendingDeletion
    }
    public var showsDeletionHold: Bool { showsNotSignedIn && status?.deletionHold == true }
    public var showsDanger: Bool {
        guard phase == .ready, let status, !status.deletionPending else { return false }
        return status.authenticated || status.meshBound
    }
    public var showsUnbind: Bool { showsDanger && status?.meshBound == true }
    public var canOpenDelete: Bool { canOpen(.settingsAccountDelete) }
    public var showsDelete: Bool { showsDanger && !afterDeletionUnbindOnly && canOpenDelete }
    /// The way to delete an account while this page cannot do it through a computer: none is paired or reachable, or the computer is
    /// not signed in. The phone can hold an account of its own then.
    public var showsWebDelete: Bool {
        phase != .checking && !showsDelete && !isDeletionUnderway && deletedNotice == nil
    }
    public var unbindLabel: String {
        if busy == .unbind { return GoatL10n.sourceText("Unbinding mesh…") }
        return afterDeletionUnbindOnly ? GoatL10n.sourceText("Finish unbinding mesh") : GoatL10n.sourceText("Unbind mesh from account")
    }
    public var unbindSubtitle: String {
        afterDeletionUnbindOnly
            ? GoatL10n.sourceText("Finish detaching this local mesh from the deleted cloud account.")
            : GoatL10n.sourceText("Detach this mesh from your GOAT Cloud account without deleting local files.")
    }

    public func openPairing() { onOpen(SettingsRouteRequest(.settingsEnvironments)) }
    public func openDelete() { onOpen(SettingsRouteRequest(.settingsAccountDelete)) }
    public func openWebDeletion() async {
        let url = CloudAccountCopy.deleteAccountURL
        actionError = await openURL(url) ? nil : AppStoreComplianceL10n.couldNotOpen(url.absoluteString, GoatL10n.activeLocale)
    }
    public func toggleAccountID() { revealedAccountID.toggle() }
    public func copyAccountID() {
        guard let id = status?.account?.accountID, !id.isEmpty else { return }
        copier.copy(id)
        copiedAccountID = true
        copiedResetTask?.cancel()
        copiedResetTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(1800))
            guard !Task.isCancelled else { return }
            self?.copiedAccountID = false
        }
    }

    public func retryWebSessions() async {
        guard let service, let machine else { return }
        await loadSideData(service: service, machineID: machine.id)
    }

    public func tickWebSessionsClock() {
        guard webSessions != nil else { return }
        publishSideData()
    }

    public func requestSignOut() {
        guard machine != nil, busy == nil, let status else { return }
        signOutPromptName = signOutName(status)
    }

    private func makeSignOutPrompt(_ accountName: String) -> SettingsConfirm {
        let name = accountName.isEmpty ? GoatL10n.sourceText("this account") : accountName
        return SettingsConfirm(
            title: GoatL10n.sourceText("Sign out"),
            message: GoatL10n.sourceText("Sign out of \(name) on \(machineLabel)? Local projects and thread history stay on that computer, while cloud relay and account sync disconnect."),
            confirmTitle: GoatL10n.sourceText("Sign out"),
            cancelTitle: GoatL10n.sourceText("Cancel"),
            isDestructive: true
        )
    }

    public func cancelSignOut() { signOutPromptName = nil }

    /// Takes the prompt the alert showed: the alert clears `signOutPrompt` before its button's task runs.
    public func confirmSignOut(_ prompt: SettingsConfirm) async {
        guard let machine, let service, busy == nil else { return }
        signOutPromptName = nil
        busy = .logout
        actionError = nil
        defer { busy = nil }
        do {
            status = try await service.logout(machineID: machine.id)
            clearSideData()
            phase = .ready
        } catch {
            // Preserve signed-in UI on action error (SettingsAccountRouteScreen.tsx:212).
            actionError = SettingsHostErrorText.message(error, fallback: "Could not sign out.")
        }
    }

    public func requestUnbind() {
        guard machine != nil, busy == nil else { return }
        asksToUnbind = true
    }

    private func makeUnbindPrompt() -> SettingsConfirm {
        SettingsConfirm(
            title: GoatL10n.sourceText("Unbind mesh from account"),
            message: GoatL10n.sourceText("Detach this mesh from your GOAT Cloud account and sign out \(machineLabel)? Local files stay on each computer, but other machines will stop syncing with this account."),
            confirmTitle: GoatL10n.sourceText("Unbind mesh"),
            cancelTitle: GoatL10n.sourceText("Cancel"),
            isDestructive: true
        )
    }

    public func cancelUnbind() { asksToUnbind = false }

    /// Takes the prompt the alert showed, as `confirmSignOut` does.
    public func confirmUnbind(_ prompt: SettingsConfirm) async {
        guard let machine, let service, busy == nil else { return }
        asksToUnbind = false
        busy = .unbind
        actionError = nil
        defer { busy = nil }
        do {
            status = try await service.unbind(machineID: machine.id)
            deletionStore.setMeshStillBound(status?.meshBound == true, for: machine.id)
            clearSideData()
            phase = .ready
        } catch {
            // Preserve signed-in UI on action error (SettingsAccountRouteScreen.tsx:244).
            actionError = SettingsHostErrorText.message(error, fallback: "Could not unbind mesh.")
        }
    }

    public func noteDeleted(_ notice: SettingsAccountDeletedNotice) {
        deletionStore.complete(deletionKey, notice: notice)
    }

    public func recordDeletionProgress(
        steps: [SettingsAccountStep],
        inFlight: Bool,
        error: String?
    ) {
        deletionStore.setProgress(
            .init(steps: steps.isEmpty ? recordedDeletionSteps : steps, inFlight: inFlight, error: error),
            for: deletionKey
        )
    }

    private var afterDeletionUnbindOnly: Bool {
        guard let status, !status.authenticated, !status.deletionPending, status.meshBound else { return false }
        return deletedNotice?.meshStillBound == true
    }

    private func signOutName(_ status: SettingsAccountStatus) -> String {
        let display = status.account?.displayName.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !display.isEmpty { return display }
        let email = status.account?.email?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return email
    }

    private func reload(initial: Bool) async {
        guard machine != nil else { phase = .noMachine; return }
        guard let service, let machine else { phase = .unavailable; clearSideData(); return }
        // Registered by the page that is on screen: SwiftUI also builds models it never shows.
        deletionStore.whenSettled(machine.id) { [weak self] in Task { await self?.refresh() } }
        isLoading = true
        if initial && status == nil { phase = .checking }
        defer { isLoading = false }
        do {
            let loaded = try await service.loadStatus(machineID: machine.id)
            status = loaded
            deletionStore.reconcile(machine.id, status: loaded)
            phase = .ready
            await loadSideData(service: service, machineID: machine.id)
        } catch {
            let fallback = SettingsAccountCopy.loadError
            phase = .failed(SettingsHostErrorText.message(error, fallback: fallback))
        }
    }

    private func loadSideData(service: any SettingsAccountServing, machineID: String) async {
        guard status?.authenticated == true, status?.account != nil else { clearSideData(); return }
        do {
            webState = try await service.loadWebSessions(machineID: machineID)
            webError = nil
        } catch {
            webError = SettingsHostErrorText.message(error, fallback: "Could not load active web sessions.")
        }
        do {
            devices = try await service.loadMeshDevices(machineID: machineID)
            meshError = nil
        } catch {
            meshError = SettingsHostErrorText.message(error, fallback: "Could not update paired devices.")
        }
        publishSideData()
    }

    private func clearSideData() {
        webSessions = nil
        meshDevices = nil
        webState = SettingsWebSessionsState()
        liveWebAlert = nil
        devices = []
    }

    private func publishSideData() {
        let rows = webState.sessions.map { session in
            let browser = [session.browserLabel, session.ipRegion].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
            return SettingsWebSessionRow(
                id: session.id,
                origin: session.origin,
                detail: browser.isEmpty ? GoatL10n.sourceText("Temporary browser") : browser,
                timeLabel: "\(session.connected ? GoatL10n.sourceText("Connected") : GoatL10n.sourceText("Idle")) · \(SettingsWebSessionClock.label(expiresAt: session.expiresAt, now: now()))",
                revokeLabel: revokingSessionID == session.id ? GoatL10n.sourceText("Revoking…") : GoatL10n.sourceText("Revoke"),
                revokeAccessibility: GoatL10n.sourceText("Revoke session on \(session.origin)")
            )
        }
        webSessions = SettingsWebSessionsPresentation(
            intro: GoatL10n.sourceText("Temporary read-only browser logins approved from this phone."),
            empty: rows.isEmpty && webError == nil ? GoatL10n.sourceText("No active temporary web sessions.") : nil,
            error: webError,
            notice: webNotice,
            pendingNotice: webState.pendingRevoke ? GoatL10n.sourceText("Revocation queued: waiting for host acknowledgement; session will stop at expiry at latest.") : nil,
            liveAlert: liveWebAlert,
            showsRevokeAll: !rows.isEmpty,
            revokeAllLabel: revokingAll ? GoatL10n.sourceText("Revoking…") : GoatL10n.sourceText("Revoke all"),
            rows: rows
        )
        let deviceRows = devices.map { device in
            SettingsMeshDeviceRow(
                id: device.id,
                name: device.name.isEmpty ? GoatL10n.sourceText("Unnamed device") : device.name,
                detail: device.kind == .computer ? GoatL10n.sourceText("Mesh computer") : "\(SettingsMeshPlatform.label(device.platform)) · \(device.connected ? GoatL10n.sourceText("Connected") : GoatL10n.sourceText("Paired phone"))",
                revokeLabel: revokingDeviceID == device.id ? GoatL10n.sourceText("Revoking…") : GoatL10n.sourceText("Revoke")
            )
        }
        meshDevices = SettingsMeshDevicesPresentation(
            intro: GoatL10n.sourceText("1-tap revocation immediately removes a device and rotates account keys."),
            empty: deviceRows.isEmpty ? GoatL10n.sourceText("No other paired phones or mesh computers listed.") : nil,
            error: meshError,
            notice: revokedDeviceName.map { GoatL10n.sourceText("Revoked \($0).") },
            rows: deviceRows,
            confirm: nil
        )
    }

    public func revokeWebSession(_ id: String) async {
        guard let service, let machine, revokingSessionID == nil, !revokingAll else { return }
        revokingSessionID = id
        publishSideData()
        defer { revokingSessionID = nil; publishSideData() }
        do {
            let result = try await service.revokeWebSession(machineID: machine.id, sessionID: id)
            if result.pending {
                webState.pendingRevoke = true
            } else {
                webNotice = "Temporary web session revoked."
                webState.sessions.removeAll { $0.id == id }
                if liveWebAlert?.sessionID == id { liveWebAlert = nil }
            }
            webError = nil
        } catch {
            webError = SettingsHostErrorText.message(error, fallback: "Could not revoke web session.")
        }
    }

    /// Revoke all asks first: it signs out every temporary web session at once.
    public func requestRevokeAllWebSessions() {
        guard revokingSessionID == nil, !revokingAll, webSessions?.showsRevokeAll == true else { return }
        webSessions?.confirm = SettingsConfirm(
            title: GoatL10n.sourceText("Revoke all web sessions?"),
            message: GoatL10n.sourceText("Every temporary web session approved from this phone signs out now."),
            confirmTitle: GoatL10n.sourceText("Revoke all"),
            cancelTitle: GoatL10n.sourceText("Cancel"),
            isDestructive: true
        )
    }

    public func cancelRevokeAllWebSessions() { publishSideData() }

    /// Runs after the alert closed, which clears the shown question first.
    public func confirmRevokeAllWebSessions(_ prompt: SettingsConfirm) async {
        await revokeAllWebSessions()
    }

    public func revokeAllWebSessions() async {
        guard let service, let machine, revokingSessionID == nil, !revokingAll else { return }
        revokingAll = true
        publishSideData()
        defer { revokingAll = false; publishSideData() }
        do {
            let result = try await service.revokeAllWebSessions(machineID: machine.id)
            if result.pending {
                webState.pendingRevoke = true
            } else {
                webNotice = "All temporary web sessions revoked."
                webState.sessions = []
                liveWebAlert = nil
            }
            webError = nil
        } catch {
            webError = SettingsHostErrorText.message(error, fallback: "Could not revoke web sessions.")
        }
    }

    public func requestRevokeMesh(_ id: String) {
        guard revokingDeviceID == nil, let device = devices.first(where: { $0.id == id }) else { return }
        let name = device.name.isEmpty ? GoatL10n.sourceText("Unnamed device") : device.name
        meshDevices?.confirm = SettingsConfirm(
            title: GoatL10n.sourceText("Revoke \(name)"),
            message: GoatL10n.sourceText("Immediately revoke \(name)'s keys and disconnect its active sessions? You can pair it again later if needed."),
            confirmTitle: GoatL10n.sourceText("Revoke"),
            cancelTitle: GoatL10n.sourceText("Cancel"),
            isDestructive: true,
            targetID: id
        )
    }

    public func cancelMeshRevoke() { publishSideData() }

    /// Takes the prompt the alert showed, which names the device: closing the alert clears the shown one first.
    public func confirmMeshRevoke(_ prompt: SettingsConfirm) async {
        guard let service, let machine, let id = prompt.targetID, revokingDeviceID == nil else { return }
        let name = devices.first { $0.id == id }?.name ?? GoatL10n.sourceText("Unnamed device")
        revokingDeviceID = id
        publishSideData()
        defer { revokingDeviceID = nil; publishSideData() }
        do {
            try await service.revokeMeshDevice(machineID: machine.id, deviceID: id)
            devices.removeAll { $0.id == id }
            revokedDeviceName = name
            meshError = nil
        } catch {
            meshError = SettingsHostErrorText.message(error, fallback: "Could not revoke device.")
        }
    }

}
enum SettingsWebSessionClock {
    static func label(expiresAt: Date?, now: Date) -> String {
        guard let expiresAt else { return GoatL10n.sourceText("Active") }
        let remaining = expiresAt.timeIntervalSince(now)
        if remaining <= 0 { return GoatL10n.sourceText("Expired") }
        if remaining < 60 { return GoatL10n.sourceText("< 1m left") }
        let minutes = Int(ceil(remaining / 60.0))
        if minutes < 60 { return GoatL10n.sourceText("\(minutes)m left") }
        let hours = minutes / 60
        let rest = minutes % 60
        return rest == 0 ? GoatL10n.sourceText("\(hours)h left") : GoatL10n.sourceText("\(hours)h \(rest)m left")
    }
}

enum SettingsMeshPlatform {
    static func label(_ platform: String?) -> String {
        switch platform?.lowercased() {
        case "ios": return "iOS"
        case "android": return "Android"
        default:
            let trimmed = platform?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return trimmed.isEmpty ? GoatL10n.sourceText("Mobile") : trimmed
        }
    }
}

extension SettingsHostErrorText {
    static func message(_ error: any Error, fallback: String) -> String {
        let described = (error as? any LocalizedError)?.errorDescription?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let described, !described.isEmpty { return described }
        return fallback
    }
}
