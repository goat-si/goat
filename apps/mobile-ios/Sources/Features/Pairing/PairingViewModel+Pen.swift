import Foundation

/// Pen pairing: dialling, 6-digit verification, identity and resume (RN ConnectionsNewRouteScreen.tsx:372-541).
extension PairingViewModel {
    enum PenInput: Equatable {
        case payload(String)
        case resume(nodeId: String)
    }

    /// Starts one Pen attempt. A newer attempt, Scan again, Cancel or leaving the screen makes this one stale,
    /// and a stale attempt never changes what the screen shows.
    /// Only a scan with this page's camera counts as one. A link from the system camera or the clipboard may come from anywhere.
    func startPenPairing(_ input: PenInput, confirmedMachine machine: String? = nil, source: InputSource = .paste) {
        let invite: String
        var input = input
        switch input {
        case .payload(let payload):
            guard !payload.pairingTrimmed.isEmpty else { return }
            // Every path that dials classifies again here, as RN startPenPairing does (ConnectionsNewRouteScreen.tsx:372-384).
            switch classifyPairingInput(payload) {
            case .penLink(_, _, let mismatch?):
                showPenError(PairingCopy.channelMismatch(mismatch))
                return
            case .penLink(let normalized, _, nil):
                input = .payload(normalized)
                invite = normalized
            default:
                return
            }
        case .resume(let nodeId):
            invite = nodeId
        }
        if penHeldInvite == invite {
            revealPairingCard()
            return
        }
        penHeldInvite = invite
        penAttempt &+= 1
        let current = penAttempt

        clearAttempt()
        scanComplete = true
        scannerLocked = false
        penError = nil
        codeVerificationInput = ""
        lastPairingCode = nil
        identityState = .idle
        confirmedMachine = machine
        penView = .dialling(replacing: false)
        revealPairingCard()
        // RN starts the cancel of the running attempt here, before the new attempt waits for it (:409-411), so a
        // queued older attempt can never cancel a newer one.
        cancelRunningPen(discardPending: !resumingPen)
        answerReplacement(replace: false)

        activePenTask = Task { [weak self] in
            await self?.runPenAttempt(input, source: source, attempt: current)
        }
    }

    private func isCurrentPen(_ attempt: UInt64) -> Bool { penAttempt == attempt }

    private func releaseInvite(_ attempt: UInt64) {
        if penAttempt == attempt { penHeldInvite = nil }
    }

    /// Add route for one computer: why this invite or saved attempt must not be dialled. Nil on every other screen.
    private func routeRefusal(_ input: PenInput) async -> String? {
        guard let target = route.routeFor else { return nil }
        await refreshPairedMachines()
        let nodeID: String, noisePub: String?
        switch input {
        // A saved attempt is listed by its row id. It dials the saved record, so there are no scanned keys to compare.
        case .resume(let node):
            let row = pairedMachines.first { $0.nodeId == node }
            (nodeID, noisePub) = (row?.penNodeID ?? node, row?.noisePubB64.flatMap(MachineKeys.canonicalKey))
        case .payload(let payload):
            noisePub = services.inviteNoisePub(payload)
            do { nodeID = try services.inviteNodeID(payload) } catch {
                return PairingCopy.penError(error as? PenPairingFailure ?? .message((error as? any LocalizedError)?.errorDescription ?? PairingFailureReason.codeDamaged.message()))
            }
        }
        return PairingRouteCheck.refusal(
            target: target, inviteNodeID: nodeID, inviteNoisePub: noisePub, paired: pairedMachines, label: pairedMachines.first { $0.environmentId == target }?.label
        )
    }

    private func pairingContext(_ source: InputSource, attempt: UInt64) -> PenPairingContext {
        PenPairingContext(source: source == .qr ? .camera : .link) { [weak self] replacement in
            guard let self, await self.isCurrentPen(attempt) else { return false }
            return await self.askReplacement(replacement)
        }
    }

    private func runPenAttempt(_ input: PenInput, source: InputSource, attempt: UInt64) async {
        let pen = services.pen
        await pendingPenCancel?.value
        guard isCurrentPen(attempt) else { return }
        if let refusal = await routeRefusal(input) {
            releaseInvite(attempt)
            guard isCurrentPen(attempt) else { return }
            showPenError(refusal)
            return
        }
        guard isCurrentPen(attempt) else { return }

        let onView: @MainActor (PenPairingView) -> Void = { [weak self] view in
            guard let self, self.isCurrentPen(attempt), view != .superseded else { return }
            self.penView = view
            if case .code(let code) = view {
                self.lastPairingCode = code
                self.codeVerificationInput = ""
            } else if view != .checking {
                self.lastPairingCode = nil
            }
        }

        penRunning = true
        let resumeNode: String?
        if case .resume(let node) = input { resumeNode = node } else { resumeNode = nil }
        resumingPen = resumeNode != nil

        let finalView: PenPairingView?
        do {
            switch input {
            case .payload(let payload): finalView = try await pen.pair(payload: payload, context: pairingContext(source, attempt: attempt), onView: onView)
            case .resume(let node): finalView = try await pen.resume(nodeId: node, onView: onView)
            }
        } catch {
            if isCurrentPen(attempt) { penRunning = false }
            releaseInvite(attempt)
            guard isCurrentPen(attempt) else { return }
            penView = nil
            lastPairingCode = nil
            penError = PairingCopy.penError(error as? PenPairingFailure ?? .message((error as? any LocalizedError)?.errorDescription ?? GoatL10n.sourceText("Failed to pair with this machine.")))
            signal(.error)
            return
        }
        if isCurrentPen(attempt) { penRunning = false }

        guard let finalView else {
            releaseInvite(attempt)
            guard isCurrentPen(attempt) else { return }
            penView = nil
            await refreshPairedMachines()
            return
        }
        if case .paired = finalView {} else { releaseInvite(attempt) }
        guard isCurrentPen(attempt) else { return }
        if finalView != .superseded {
            // An inconclusive resume shows the saved attempt's actions again (connectionsNewRouteHelpers.ts:9-13).
            if let resumeNode, finalView == .notConfirmed {
                penView = .pendingUnresolved(nodeId: resumeNode)
            } else {
                penView = finalView
            }
        }

        switch finalView {
        case .paired(let machineNodeId):
            lastPairingCode = nil
            signal(.success)
            identityState = .identifying
            await refreshPairedMachines()
            guard isCurrentPen(attempt) else { return }
            var outcome: PenIdentityOutcome = .completed
            do {
                if let identified = try await pen.identified() { outcome = identified }
            } catch {
                outcome = .pending
            }
            guard isCurrentPen(attempt) else { return }
            await refreshPairedMachines()
            if selectingHub {
                await selectPairedPenHub(outcome: outcome, machineNodeId: machineNodeId, attempt: attempt)
            }
            if isCurrentPen(attempt) { identityState = .init(rawValue: outcome.rawValue) ?? .pending }
        case .refused, .notPaired:
            if resumeNode != nil { await refreshPairedMachines() }
            lastPairingCode = nil
            signal(.error)
        default:
            if resumeNode != nil { await refreshPairedMachines() }
        }
    }

    /// Makes a newly paired machine the hub once its identity completed (penHubPairing.ts:70-92).
    private func selectPairedPenHub(outcome: PenIdentityOutcome, machineNodeId: String?, attempt: UInt64) async {
        guard outcome == .completed, let machineNodeId else { return }
        guard let paired = pairedMachines.first(where: { $0.nodeId == machineNodeId }),
              let environmentId = paired.environmentId, !paired.refused else { return }
        do {
            if try await completeHubPairing(pairedEnvironmentId: environmentId, isCurrent: { [weak self] in self?.penAttempt == attempt }) {
                await refreshPairedMachines()
            }
        } catch {
            guard isCurrentPen(attempt) else { return }
            completionError = (error as? any LocalizedError)?.errorDescription ?? PairingCopy.hubSaveFailed
        }
    }

    // MARK: Card actions

    /// Digits only, at most six (PairingViewCard.tsx:255).
    public func setCodeVerification(_ text: String) {
        codeVerificationInput = String(text.filter { $0.isASCII && $0.isNumber }.prefix(6))
    }

    public func penScanAgain() {
        resetPenPairingAndScanAgain(discardStuck: false)
    }

    public func penCancel() {
        resetPenPairingAndScanAgain(discardStuck: true)
    }

    public func discardPendingAndScanAgain() {
        resetPenPairingAndScanAgain(discardStuck: true)
    }

    public func resumePending() {
        guard case .pendingUnresolved(let nodeId) = displayedPenView else { return }
        startPenPairing(.resume(nodeId: nodeId))
    }

    /// RN resetPenPairingAndScanAgain (ConnectionsNewRouteScreen.tsx:500-521).
    private func resetPenPairingAndScanAgain(discardStuck: Bool) {
        let pendingNode: String? = {
            if case .pendingUnresolved(let node) = displayedPenView { return node }
            return nil
        }()
        approvalParked = false
        penAttempt &+= 1
        answerReplacement(replace: false)
        penHeldInvite = nil
        penView = nil
        penError = nil
        identityState = .idle
        codeVerificationInput = ""
        lastPairingCode = nil
        scanComplete = false
        scannerLocked = false
        let pen = services.pen
        var discard: (@MainActor () async -> Void)?
        if discardStuck {
            discard = { [weak self] in
                await pen.discardPending(nodeId: pendingNode)
                await self?.refreshPairedMachines()
            }
        }
        cancelRunningPen(discardPending: discardStuck, then: discard)
    }

    /// RN `cancelRunningPenController` (ConnectionsNewRouteScreen.tsx:234-245): cancels the running attempt, if any, and
    /// chains that cancel, and `then` after it, into `pendingPenCancel`, which the next attempt awaits before dialling
    /// (:410-411). Cancel chains the discard of a stuck machine the same way (:513-519).
    func cancelRunningPen(discardPending: Bool, then follow: (@MainActor () async -> Void)? = nil) {
        // Every caller makes the running attempt stale (a new attempt, Cancel, Scan again, leaving the page); its task
        // stops here instead of running to its end (P18C-01).
        activePenTask?.cancel()
        let wasRunning = penRunning
        penRunning = false
        guard wasRunning || follow != nil else { return }
        let pen = services.pen
        let previous = pendingPenCancel
        let cancelling = Task { @MainActor in
            if wasRunning { await pen.cancelActivePairing(discardPending: discardPending) }
        }
        pendingPenCancel = Task { @MainActor in
            await previous?.value
            await cancelling.value
            await follow?()
        }
    }

    /// "Cancel pairing?" when leaving during an attempt (usePairingLifecycleGuards.ts:257-300).
    public var leaveConfirmation: (title: String, message: String)? {
        guard penPairingActive else { return nil }
        let inCode: Bool = {
            switch penView {
            case .code, .checking: return true
            default: return false
            }
        }()
        return (
            GoatL10n.sourceText("Cancel pairing?"),
            inCode
                ? GoatL10n.sourceText("Leaving now will cancel this verification code. You will need a new QR code from GOAT Desktop to pair.")
                : GoatL10n.sourceText("Leaving now will cancel this pairing attempt.")
        )
    }

    // MARK: Paired machines and the incoming link

    func refreshPairedMachines(showLoading: Bool = false) async {
        if showLoading { pairedMachinesLoading = true }
        defer { pairedMachinesLoading = false }
        do {
            let before = pairedMachines.map(\.nodeId)
            pairedMachines = try await services.pen.pairedMachines()
            pendingNodeIds = await services.pen.pendingNodeIds()
            pairedMachinesError = nil
            let changed = pairedMachinesLoaded && before != pairedMachines.map(\.nodeId)
            pairedMachinesLoaded = true
            if changed { await onMachinesChanged?() }
        } catch {
            pairedMachinesError = (error as? any LocalizedError)?.errorDescription ?? GoatL10n.sourceText("Could not load paired machines.")
        }
    }

    public func retryIdentity() async {
        guard !retryingIdentity else { return }
        retryingIdentity = true
        pairedMachinesError = nil
        defer { retryingIdentity = false }
        do {
            try await services.pen.recoverMachineIdentities()
            await refreshPairedMachines()
        } catch {
            pairedMachinesError = (error as? any LocalizedError)?.errorDescription ?? GoatL10n.sourceText("Could not finish machine setup.")
        }
    }

    /// Inspects an OS-camera invite before anything dials (IncomingPenLinkCard.tsx:16-31). The card is there since the page
    /// opened, so the person may have cancelled it before or meanwhile.
    func inspectIncomingLink() async {
        guard let link = route.penDeepLink, incomingLink == .loading else { return }
        incomingLinkProblem = nil
        guard let payload = incomingPenPayload(link) else {
            incomingLink = .invalid
            return
        }
        do {
            let machine = try await services.pen.inspectInvite(payload: payload)
            if incomingLink == .loading { incomingLink = .ready(machine: machine) }
        } catch {
            guard incomingLink == .loading else { return }
            incomingLinkProblem = error as? PairingFailureReason
            incomingLink = .invalid
        }
    }

    public func confirmIncomingLink() {
        guard case .ready(let machine) = incomingLink, let link = route.penDeepLink,
              let payload = incomingPenPayload(link) else { return }
        incomingLink = nil
        startPenPairing(.payload(payload), confirmedMachine: machine)
    }

    /// RN `resolvePenPairingDeepLink` (`penPairingLink.ts:18-34`): the OS camera link carries only the `pen` value.
    /// A full payload is used as is; a bare one gets the scheme of this build's Pen channel, then the classifier checks
    /// the payload and the channel. Blank or malformed values are invalid.
    func incomingPenPayload(_ penParam: String) -> String? {
        let trimmed = withPenScheme(penParam).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let rebuilt = "\(PairingInputClassifier.canonicalScheme(for: currentChannel))://pair?pen=\(trimmed)"
        // Whole-string checks only (RN `isPenPairingQrPayload`): prose around a link is not an invite.
        guard let link = [trimmed, rebuilt].first(where: PairingInputClassifier.isPenPairingQrPayload) else { return nil }
        guard case .penLink(let payload, _, nil) = PairingInputClassifier.classify(link, currentChannel: currentChannel) else {
            return nil
        }
        return payload
    }

    public func cancelIncomingLink() {
        incomingLink = nil
    }
}
