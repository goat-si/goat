import Foundation
import Observation

public enum PairingCodeCheck: Sendable, Equatable {
    case incomplete
    case match
    case mismatch
}

public enum IncomingPenLinkState: Sendable, Equatable {
    case loading
    case ready(machine: String)
    case invalid
}

/// "Remove {hub}?" asked before Change machine removes the old hub when machines depend on it
/// (RN confirmHubRemoval.ts:12-28).
public struct HubRemovalPrompt: Sendable, Equatable {
    public let label: String
    public let notice: String
    public var title: String { "Remove \(label)?" }
    public var message: String { "The new hub is connected. \(notice)" }
    public var keepTitle: String { "Keep \(label)" }
    public static let removeTitle = "Remove"
}

public enum PairingFeedback: Sendable, Equatable {
    case success
    case error
}

/// Add Environment (RN ConnectionsNewRouteScreen.tsx). Holds every state the screen shows; the view only renders.
@Observable
@MainActor
public final class PairingViewModel: Identifiable {
    public nonisolated var id: ObjectIdentifier { ObjectIdentifier(self) }

    enum InputSource { case qr, paste, penField }
    enum ManualField { case hub, pen }

    let client: any PairingClient
    let identity: GoatAppIdentity
    let route: AddEnvironmentRoute
    let services: PairingServices

    /// Opens 12C's approval sheet with the raw scanned or pasted string.
    @ObservationIgnored public var onApprovalQR: ((String) -> Void)?
    /// Builds 12C's `QrApprovalViewModel` when `AddEnvironmentView` presents `QrApprovalSheetView` directly (`P0-19`).
    @ObservationIgnored public var makeApprovalViewModel: (@MainActor (String) -> QrApprovalViewModel?)?
    /// Leaves Add Environment after a finished pairing (RN leaveSettingsPage / replace Home).
    @ObservationIgnored public var onFinished: (() -> Void)?
    /// Runs when the paired machines change after the first load (a pairing, a replaced hub), so the workspace and
    /// every list that follows it show the same machines as this page without waiting for Done.
    @ObservationIgnored public var onMachinesChanged: (@MainActor () async -> Void)?
    var pairedMachinesLoaded = false

    public private(set) var pairingReady = false
    public private(set) var machines: [MachineSummary] = []
    public private(set) var storedHubId: String?
    var openedIntent: ConnectHubIntent?
    public private(set) var hubLoadError: String?

    public private(set) var cameraPermission: CameraPermissionState = .undetermined
    public internal(set) var scanComplete = false
    var scannerLocked = false
    var approvalParked = false
    public private(set) var approvalSheetOpen = false
    public private(set) var activeApprovalViewModel: QrApprovalViewModel?
    public var showsCameraAccessAlert = false
    public private(set) var pastingClipboard = false

    public var advancedExpanded: Bool
    /// Lane 12C's account card above the scan card, when the client serves the account calls (`PairingAccountCard`).
    public var accountCard: CloudWorkspacesViewModel?
    /// RN `<MobileAccountSignInCard disabled={isSubmitting || penPairingActive} />` (ConnectionsNewRouteScreen.tsx:900).
    public var accountCardDisabled: Bool { isSubmitting || penPairingActive }
    /// RN `NoAccountPairingNotes` drops "Without an account…" when the phone has an account
    /// (PairingScanCard.tsx:23-38, ConnectionsNewRouteScreen.tsx:104,941). RN reads its saved relay session; native has
    /// none yet, so the account card's signed-in state stands for it.
    public var showsNoAccountNote: Bool { !(accountCard?.account.hasAccount ?? false) }
    /// The page's next scroll (`PairingScrollRequest`).
    public private(set) var scrollRequest: PairingScrollRequest?
    public private(set) var hostInput = ""
    public private(set) var codeInput = ""
    public private(set) var penLinkInput = ""
    var lastEditedManualField: ManualField = .hub

    public private(set) var isSubmitting = false
    public private(set) var pairingConnectionError: String?
    public internal(set) var completionError: String?
    public private(set) var diagnosis: PairingDiagnosis?

    public internal(set) var penView: PenPairingView?
    public internal(set) var penError: String?
    public internal(set) var identityState: PenIdentityState = .idle
    public internal(set) var codeVerificationInput = ""
    public internal(set) var lastPairingCode: String?
    public internal(set) var confirmedMachine: String?
    public internal(set) var pairedMachines: [PenPairedMachine] = []
    public internal(set) var pairedMachinesError: String?
    public internal(set) var pairedMachinesLoading = false
    public internal(set) var retryingIdentity = false
    public internal(set) var pendingNodeIds: [String] = []
    public internal(set) var incomingLink: IncomingPenLinkState?
    public internal(set) var hubRemovalPrompt: HubRemovalPrompt?
    public internal(set) var feedback: (event: PairingFeedback, count: Int) = (.success, 0)
    public internal(set) var activePenTask: Task<Void, Never>?

    var attempt: UInt64 = 0
    var penAttempt: UInt64 = 0
    var penRunning = false
    /// Every Pen cancel not finished yet, chained (RN `pendingCancelRef`); the next attempt waits for it.
    var pendingPenCancel: Task<Void, Never>?
    var resumingPen = false
    var penHeldInvite: String?
    @ObservationIgnored var hubRemovalContinuation: CheckedContinuation<Bool, Never>?

    public init(client: any PairingClient, identity: GoatAppIdentity, route: AddEnvironmentRoute = AddEnvironmentRoute(), services: PairingServices? = nil) {
        self.client = client
        self.identity = identity
        self.route = route
        self.services = services ?? PairingServices(
            pen: UnattachedPenPairingService(),
            approvalScan: PairingApprovalScan.live,
            camera: SystemPairingCameraAccess(),
            clipboard: SystemPairingClipboard(),
            hubStore: UnattachedPairingHubStore(),
            isNetworkOffline: { false }
        )
        self.advancedExpanded = route.routeFor != nil
    }

    /// The workspace shell's entry point: shipping services wired onto the workspace client (fail-closed if unbound).
    public convenience init(client: any GoatCoreClientProtocol, identity: GoatAppIdentity, route: AddEnvironmentRoute = AddEnvironmentRoute()) {
        self.init(client: GoatCorePairingClient(client), identity: identity, route: route, services: .system(for: client))
    }

    // MARK: Derived state

    public var intent: ConnectHubIntent {
        openedIntent ?? ConnectHubIntent.resolve(requested: route.intent, routeFor: route.routeFor, savedEnvironmentCount: machines.count)
    }

    public var title: String { PairingCopy.title(for: intent) }
    public var scanHint: String { PairingCopy.scanHint(for: intent) }
    var selectingHub: Bool { intent == .hub || intent == .changeHub }
    public var cameraAvailable: Bool { services.camera.isCameraAvailable }
    public var isOffline: Bool { services.isNetworkOffline() }
    public var penPairingActive: Bool { penView?.isActive ?? false }

    public var isCameraActive: Bool {
        cameraAvailable && cameraPermission == .granted && !scanComplete && !approvalSheetOpen
            && pairingReady && !isSubmitting && !penPairingActive
    }

    public var actionsDisabled: Bool { isSubmitting || penPairingActive || !pairingReady }
    var connectDisabled: Bool { actionsDisabled || hostInput.pairingTrimmed.isEmpty }
    public var penLinkSubmitDisabled: Bool { actionsDisabled || penLinkInput.pairingTrimmed.isEmpty }
    public var hubSubmitDisabled: Bool { connectDisabled }
    public var showsHeaderSubmit: Bool { advancedExpanded }

    var headerSubmitsPen: Bool {
        (lastEditedManualField == .pen && !penLinkInput.pairingTrimmed.isEmpty) || (hostInput.pairingTrimmed.isEmpty && !penLinkInput.pairingTrimmed.isEmpty)
    }

    public var headerSubmitDisabled: Bool { headerSubmitsPen ? penLinkSubmitDisabled : connectDisabled }
    public var errorMessage: String? { completionError ?? pairingConnectionError ?? hubLoadError }
    public var networkNotice: String? { isOffline ? PairingCopy.phoneOffline : nil }

    /// The Pen card's view: the live attempt, else an earlier attempt still pending (ConnectionsNewRouteScreen.tsx:208-213).
    public var displayedPenView: PenPairingView? {
        if case .paired(let node) = penView, pairedMachines.contains(where: { $0.nodeId == node && $0.refused }) { return nil }
        if let penView { return penView }
        if penError == nil, let node = pendingNodeIds.first { return .pendingUnresolved(nodeId: node) }
        return nil
    }

    /// Paired machines other than ones still pending (ConnectionsNewRouteScreen.tsx:944-946).
    public var listedPairedMachines: [PenPairedMachine] {
        pairedMachines.filter { !pendingNodeIds.contains($0.nodeId) }
    }

    /// The phone only compares; approval happens on GOAT Desktop (PairingViewCard.tsx:214-219).
    public var codeCheck: PairingCodeCheck {
        guard case .code(let code) = penView else { return .incomplete }
        let expected = code.filter { $0.isASCII && $0.isNumber }
        guard codeVerificationInput.count == 6 else { return .incomplete }
        return codeVerificationInput == expected ? .match : .mismatch
    }

    /// Done is hidden while a new hub is still being identified (ConnectionsNewRouteScreen.tsx:897).
    public var showsDone: Bool { !(selectingHub && identityState == .identifying) }

    var currentChannel: PenBuildChannel? {
        switch identity.penChannel {
        case .dev: return .dev
        case .release: return .release
        }
    }

    /// A pair link on this build's own URL scheme, moved onto the Pen channel scheme (`rewritingAppScheme`).
    func withPenScheme(_ raw: String) -> String {
        PairingInputClassifier.rewritingAppScheme(raw, appScheme: identity.urlScheme, currentChannel: currentChannel)
    }

    /// Every scanned, pasted or typed string is classified here, after the build's own scheme is moved onto the Pen one.
    func classifyPairingInput(_ raw: String) -> ClassifiedPairingInput {
        let classified = PairingInputClassifier.classify(withPenScheme(raw), currentChannel: currentChannel)
        if case .unrecognized(.notGoatQR) = classified,
           PairingInputClassifier.isAppSchemePairLinkWithoutPen(raw, appScheme: identity.urlScheme) {
            return .unrecognized(.missingPenParam)
        }
        return classified
    }

    var replaceEnvironmentId: String? {
        route.replaceEnvironmentId
            ?? machines.first(where: { $0.id == storedHubId })?.id
            ?? machines.first?.id
    }

    var replacedHubLabel: String {
        let id = replaceEnvironmentId ?? ""
        return machines.first(where: { $0.id == id })?.name ?? id
    }

    // MARK: Lifecycle

    /// Loads the saved machines and hub; actions stay disabled until both are known (ConnectionsNewRouteScreen.tsx:105-131).
    public func load() async {
        cameraPermission = services.camera.currentStatus()
        machines = (try? await client.loadMachines()) ?? []
        do {
            storedHubId = try await services.hubStore.storedHubId()
            hubLoadError = nil
            pairingReady = true
        } catch {
            hubLoadError = "Couldn't load the saved hub. Reopen this screen to try again."
        }
        if pairingReady && openedIntent == nil {
            openedIntent = ConnectHubIntent.resolve(requested: route.intent, routeFor: route.routeFor, savedEnvironmentCount: machines.count)
        }
        await refreshPairedMachines(showLoading: true)
        await inspectIncomingLink()
    }

    /// Leaving the screen ends every attempt; a Pen attempt in progress is cancelled (ConnectionsNewRouteScreen.tsx:247-255).
    public func teardown() {
        attempt &+= 1
        penAttempt &+= 1
        penHeldInvite = nil
        answerHubRemoval(remove: false)
        cancelRunningPen(discardPending: !resumingPen)
    }

    // MARK: Scanner

    public func scanPressed() async {
        guard !isSubmitting, pairingReady, cameraAvailable else { return }
        clearAttempt()
        let result = await services.camera.requestAccess()
        cameraPermission = services.camera.currentStatus()
        if result.granted {
            approvalParked = false
            scanComplete = false
            return
        }
        if result.canAskAgain { return }
        showsCameraAccessAlert = true
    }

    public func cancelScan() {
        scanComplete = true
    }

    /// A camera frame (ConnectionsNewRouteScreen.tsx:685-699).
    public func handleScan(_ raw: String) async {
        guard !approvalParked, !scannerLocked, !scanComplete, !isSubmitting, pairingReady, !penPairingActive else { return }
        scannerLocked = true
        let accepted = await handleClassifiedInput(raw, source: .qr)
        if accepted {
            scannerLocked = false
        } else {
            Task { [weak self] in
                try? await Task.sleep(for: .milliseconds(600))
                self?.scannerLocked = false
            }
        }
    }

    public func approvalSheetClosed() {
        approvalSheetOpen = false
        activeApprovalViewModel = nil
    }

    public func approvalDidComplete(kind: QrApprovalKind) {
        _ = kind
        signal(.success)
        Task { await refreshPairedMachines() }
    }

    public func pastePairingLink() async {
        guard !pastingClipboard, !isSubmitting, !penPairingActive, pairingReady else { return }
        pastingClipboard = true
        defer { pastingClipboard = false }
        switch await services.clipboard.readText() {
        case .text(let text):
            _ = await handleClassifiedInput(text, source: .paste)
        case .notPasted:
            showPenError(PairingCopy.clipboardNotPasted)
            advancedExpanded = true
        case .failed:
            showPenError(PairingCopy.clipboardFailed)
            advancedExpanded = true
        }
    }

    /// Routes one scanned, pasted or typed string (ConnectionsNewRouteScreen.tsx:554-594).
    @discardableResult
    func handleClassifiedInput(_ raw: String, source: InputSource) async -> Bool {
        switch services.approvalScan(raw) {
        case .approval:
            if let onApprovalQR {
                approvalParked = true
                penError = nil
                scanComplete = true
                scannerLocked = false
                approvalSheetOpen = true
                onApprovalQR(raw)
                return true
            }
            if let approvalVM = makeApprovalViewModel?(raw) {
                approvalParked = true
                penError = nil
                scanComplete = true
                scannerLocked = false
                approvalSheetOpen = true
                activeApprovalViewModel = approvalVM
                return true
            }
            showPenError(PairingCopy.approvalInvalid)
            return false
        case .expired(let target):
            showPenError(PairingCopy.approvalExpired(target))
            return false
        case .invalid:
            showPenError(PairingCopy.approvalInvalid)
            return false
        case .notApprovalQR:
            break
        }
        let classified = classifyPairingInput(raw)
        switch classified {
        case .penLink(let payload, _, let mismatch):
            if let mismatch {
                showPenError(PairingCopy.channelMismatch(mismatch))
                return true
            }
            penLinkInput = payload
            startPenPairing(.payload(payload))
            return true
        case .hubLink(let pairingURL, let host, let code):
            hostInput = host
            codeInput = code
            scanComplete = true
            scannerLocked = false
            await connectAndClose(pairingURL)
            return true
        case .empty, .sasCode, .unrecognized:
            showPenError(PairingCopy.rejectedInput(classified) ?? PairingCopy.pairFailedFallback)
            return false
        }
    }

    func showPenError(_ message: String) {
        penView = nil
        penError = message
        signal(.error)
        revealPairingCard()
    }

    func signal(_ event: PairingFeedback) {
        feedback = (event, feedback.count + 1)
    }

    // MARK: Advanced

    public func toggleAdvanced() {
        advancedExpanded.toggle()
    }

    /// "Enter link manually" on the scan card (ConnectionsNewRouteScreen.tsx:926-929).
    public func enterManual() {
        advancedExpanded = true
        scrollRequest = .next(.manualInput, after: scrollRequest)
    }

    /// RN `revealPairingCardAtTop` (ConnectionsNewRouteScreen.tsx:336-350): the page dismisses the keyboard and
    /// scrolls up to the pairing card, which sits above the scan card while the Pen field is at the bottom.
    func revealPairingCard() {
        scrollRequest = .next(.pairingCard, after: scrollRequest)
    }

    public func hostChanged(_ value: String) {
        // The field writes its unchanged text back when the keyboard goes away; RN onChangeText only fires on an edit.
        guard value != hostInput else { return }
        lastEditedManualField = .hub
        let pen = withPenScheme(value)
        if PairingInputClassifier.isPenPairingQrPayload(pen) {
            hostInput = value.pairingTrimmed
            codeInput = ""
            startPenPairing(.payload(pen.pairingTrimmed))
            return
        }
        let parsed = PairingAddress.parse(value)
        if !parsed.code.isEmpty {
            hostInput = parsed.host
            codeInput = parsed.code
        } else {
            hostInput = value
        }
        clearAttempt()
    }

    public func codeChanged(_ value: String) {
        guard value != codeInput else { return }
        lastEditedManualField = .hub
        codeInput = value
        clearAttempt()
    }

    public func penLinkChanged(_ value: String) {
        guard value != penLinkInput else { return }
        lastEditedManualField = .pen
        penLinkInput = value
        penError = nil
        if case .penLink(let payload, _, nil) = classifyPairingInput(value) {
            startPenPairing(.payload(payload))
        }
    }

    public func submitPenLink() async {
        let trimmed = penLinkInput.pairingTrimmed
        guard !trimmed.isEmpty else { return }
        await handleClassifiedInput(trimmed, source: .penField)
    }

    public func headerSubmit() async {
        if headerSubmitsPen {
            await submitPenLink()
        } else {
            await submitHub()
        }
    }

    /// Address + Code (ConnectionsNewRouteScreen.tsx:774-795).
    public func submitHub() async {
        let classified = classifyPairingInput(hostInput)
        if case .penLink(let payload, _, _) = classified {
            startPenPairing(.payload(payload))
            return
        }
        if case .unrecognized(.approvalQR) = classified {
            diagnosis = nil
            pairingConnectionError = PairingCopy.approvalInvalid
            return
        }
        if case .sasCode = classified, codeInput.pairingTrimmed.isEmpty {
            diagnosis = nil
            pairingConnectionError = PairingCopy.rejectedInput(classified)
            return
        }
        if PairingAddress.looksLikeGoat2Pairing(host: hostInput, code: codeInput) {
            diagnosis = nil
            pairingConnectionError = PairingCopy.goat2Lookalike
            return
        }
        await connectAndClose(PairingAddress.build(host: hostInput, code: codeInput), manual: true)
    }

    func clearAttempt() {
        attempt &+= 1
        isSubmitting = false
        pairingConnectionError = nil
        diagnosis = nil
        completionError = nil
    }

    // MARK: GOAT 1 hub link

    /// Pairs a hub link, then remembers the hub and finishes Change machine (ConnectionsNewRouteScreen.tsx:701-772).
    func connectAndClose(_ pairingURL: String, manual: Bool = false) async {
        guard !isSubmitting, pairingReady else { return }
        attempt &+= 1
        let current = attempt
        isSubmitting = true
        pairingConnectionError = nil
        diagnosis = nil
        completionError = nil
        defer { if attempt == current { isSubmitting = false } }

        let machine: MachineSummary
        do {
            machine = try await client.pairMachine(input: .pairingURI(pairingURL))
        } catch {
            guard attempt == current else { return }
            let coreError = error as? GoatCoreError ?? .rpcFailure(message: error.localizedDescription)
            pairingConnectionError = coreError.localizedDescription
            diagnosis = PairingDiagnosis.diagnose(host: PairingAddress.parse(pairingURL).host, error: coreError, isOffline: isOffline)
            if manual { advancedExpanded = true }
            signal(.error)
            return
        }
        guard attempt == current else { return }
        do {
            guard try await completeHubPairing(pairedEnvironmentId: machine.id, isCurrent: { [weak self] in self?.attempt == current }) else { return }
        } catch {
            guard attempt == current else { return }
            completionError = (error as? any LocalizedError)?.errorDescription ?? PairingCopy.hubSaveFailed
            if manual { advancedExpanded = true }
            return
        }
        signal(.success)
        onFinished?()
    }

    /// RN rememberAndReplaceHub + finishHubPairing (penHubPairing.ts:48-63, connectHubIntent.ts:49-78).
    /// Returns false when stale or when the old hub could not be removed.
    func completeHubPairing(pairedEnvironmentId: String, isCurrent: @escaping () -> Bool) async throws -> Bool {
        guard isCurrent() else { return false }
        try await services.hubStore.remember(intent: intent, pairedEnvironmentId: pairedEnvironmentId)
        guard isCurrent() else { return false }
        guard intent == .changeHub, let replaceId = replaceEnvironmentId, replaceId != pairedEnvironmentId else { return true }
        let label = replacedHubLabel
        if let notice = HubDependents.notice(dependentLabels: services.hubStore.dependentLabels(hubEnvironmentId: replaceId), hubLabel: label) {
            let remove = await askHubRemoval(HubRemovalPrompt(label: label, notice: notice))
            if !remove { return isCurrent() }
        }
        guard isCurrent() else { return false }
        do {
            try await client.removeMachine(id: replaceId)
            DevicePullRequestRoutingStore.forget(environmentID: replaceId)
        } catch {
            guard isCurrent() else { return false }
            completionError = PairingCopy.hubRemovalFailed(label)
            signal(.error)
            return false
        }
        return isCurrent()
    }

    func askHubRemoval(_ prompt: HubRemovalPrompt) async -> Bool {
        // A newer prompt ends an older one as Keep, so no waiter is left hanging.
        hubRemovalContinuation?.resume(returning: false)
        hubRemovalContinuation = nil
        hubRemovalPrompt = prompt
        return await withCheckedContinuation { hubRemovalContinuation = $0 }
    }

    public func answerHubRemoval(remove: Bool) {
        hubRemovalPrompt = nil
        hubRemovalContinuation?.resume(returning: remove)
        hubRemovalContinuation = nil
    }

    public func done() {
        onFinished?()
    }
}

extension String {
    var pairingTrimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
}

extension PairingViewModel: Hashable {
    public nonisolated static func == (lhs: PairingViewModel, rhs: PairingViewModel) -> Bool { lhs === rhs }
    public nonisolated func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }
}
