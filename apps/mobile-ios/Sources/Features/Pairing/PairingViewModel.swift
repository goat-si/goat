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
    public var title: String { GoatL10n.sourceText("Remove \(label)?") }
    public var message: String { GoatL10n.sourceText("The new hub is connected.") + " " + notice }
    public var keepTitle: String { GoatL10n.sourceText("Keep \(label)") }
    public static var removeTitle: String { GoatL10n.sourceText("Remove") }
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
    /// No computer was paired when this page opened. It stays so until the page closes, so the first one can be greeted.
    public private(set) var isFirstConnection = false
    enum Field { case code, link }
    /// The fields of the page that have the cursor.
    @ObservationIgnored private var typing: Set<Field> = []
    var isTyping: Bool { !typing.isEmpty }

    func setTyping(_ isTyping: Bool, in field: Field) {
        if isTyping { typing.insert(field) } else { typing.remove(field) }
    }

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
    /// The account card waits while a pairing runs (ConnectionsNewRouteScreen.tsx:900).
    public var accountCardDisabled: Bool { penPairingActive }
    /// RN `NoAccountPairingNotes` drops "Without an account…" when the phone has an account
    /// (PairingScanCard.tsx:23-38, ConnectionsNewRouteScreen.tsx:104,941). RN reads its saved relay session; native has
    /// none yet, so the account card's signed-in state stands for it.
    public var showsNoAccountNote: Bool { !(accountCard?.account.hasAccount ?? false) }
    /// The page's next scroll (`PairingScrollRequest`).
    public private(set) var scrollRequest: PairingScrollRequest?
    public private(set) var penLinkInput = ""
    /// Whether iOS lets GOAT show alerts, for the card on this page. Unsupported without a notification service.
    public internal(set) var notificationPermission: SettingsNotificationPermission = .unsupported

    public internal(set) var completionError: String?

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
    /// Why an invite from the iOS Camera cannot be used, when the parser can tell.
    var incomingLinkProblem: PairingFailureReason?
    public internal(set) var hubRemovalPrompt: HubRemovalPrompt?
    /// Another computer answers under the name of a checked one.
    public internal(set) var replacePrompt: CheckedMachineReplacement?
    @ObservationIgnored var replaceContinuation: CheckedContinuation<Bool, Never>?
    public internal(set) var feedback: (event: PairingFeedback, count: Int) = (.success, 0)
    public internal(set) var activePenTask: Task<Void, Never>?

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

    /// With nothing paired when the page opened, it is about the first machine until the page is left, also for a link.
    public var title: String { PairingCopy.title(for: isFirstConnection ? .hub : intent, hasMachines: !machines.isEmpty || !pairedMachines.isEmpty) }
    public var scanHint: String { PairingCopy.scanHint(for: intent) }
    var selectingHub: Bool { intent == .hub || intent == .changeHub }
    public var cameraAvailable: Bool { services.camera.isCameraAvailable }
    public var isOffline: Bool { services.isNetworkOffline() }
    public var penPairingActive: Bool { penView?.isActive ?? false }

    public var isCameraActive: Bool {
        cameraAvailable && cameraPermission == .granted && !scanComplete && !approvalSheetOpen
            && pairingReady && !penPairingActive
    }

    public var actionsDisabled: Bool { penPairingActive || !pairingReady }
    public var penLinkSubmitDisabled: Bool { actionsDisabled || penLinkInput.pairingTrimmed.isEmpty }
    public var showsHeaderSubmit: Bool { advancedExpanded }

    public var headerSubmitDisabled: Bool { penLinkSubmitDisabled }
    public var errorMessage: String? { completionError ?? hubLoadError }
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
        // The card of the link is there before the rest of the page is ready, so nothing moves when the link was read.
        if route.penDeepLink != nil { incomingLink = .loading }
        machines = (try? await client.loadMachines()) ?? []
        // The greeting face comes with the moment the buttons start to work, so none of them moves under a finger.
        let mayBeFirst = machines.isEmpty && route.routeFor == nil
        if mayBeFirst { await refreshPairedMachines(showLoading: true) }
        do {
            storedHubId = try await services.hubStore.storedHubId()
            hubLoadError = nil
            pairingReady = true
            noteFirstConnection()
        } catch {
            hubLoadError = GoatL10n.sourceText("Couldn't load the saved hub. Reopen this screen to try again.")
        }
        if pairingReady && openedIntent == nil {
            openedIntent = ConnectHubIntent.resolve(requested: route.intent, routeFor: route.routeFor, savedEnvironmentCount: machines.count)
        }
        if !mayBeFirst { await refreshPairedMachines(showLoading: true) }
        await inspectIncomingLink()
        // Last, because iOS can take many seconds to answer after a restart. Pairing does not need it.
        await refreshNotificationPermission()
    }

    /// Called when the page knows its machines, and again when it opens again.
    func noteFirstConnection() {
        isFirstConnection = pairingReady && route.routeFor == nil && machines.isEmpty && pairedMachines.isEmpty && pairedMachinesError == nil
    }

    /// Leaving the screen ends every attempt; a Pen attempt in progress is cancelled (ConnectionsNewRouteScreen.tsx:247-255).
    public func teardown() {
        penAttempt &+= 1
        penHeldInvite = nil
        answerHubRemoval(remove: false)
        answerReplacement(replace: false)
        cancelRunningPen(discardPending: !resumingPen)
    }

    // MARK: Scanner

    public func scanPressed() async {
        guard pairingReady, cameraAvailable else { return }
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
        guard !approvalParked, !scannerLocked, !scanComplete, pairingReady, !penPairingActive else { return }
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
        guard !pastingClipboard, !penPairingActive, pairingReady else { return }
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
            startPenPairing(.payload(payload), source: source)
            return true
        case .hubLink, .empty, .sasCode, .unrecognized:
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

    public func penLinkChanged(_ value: String) {
        guard value != penLinkInput else { return }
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

    func clearAttempt() {
        completionError = nil
    }

    // MARK: Change machine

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

    func askReplacement(_ prompt: CheckedMachineReplacement) async -> Bool {
        answerReplacement(replace: false)
        replacePrompt = prompt
        return await withCheckedContinuation { replaceContinuation = $0 }
    }

    public func answerReplacement(replace: Bool) {
        replacePrompt = nil
        replaceContinuation?.resume(returning: replace)
        replaceContinuation = nil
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
