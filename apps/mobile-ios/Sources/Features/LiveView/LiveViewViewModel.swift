import Foundation
import Observation

/// Observable MainActor ViewModel for the GOAT 2 Native iOS Live View surface.
/// Enforces fail-closed privacy curtain visibility, lease gating, and zero-retention keystroke redaction.
@Observable
@MainActor
public final class LiveViewViewModel {
    public let client: any LiveViewClientProtocol
    private let nowProvider: @Sendable () -> UInt64

    public private(set) var loadState: LiveViewLoadState = .idle
    public private(set) var sessions: [LiveViewSession] = []
    public private(set) var selectedSessionId: String?

    /// Ephemeral secure input buffer. Wiped immediately on send, emergency stop, or curtain engage.
    public var pendingSecureText: String = ""
    public private(set) var keystrokeState: RedactedKeystrokeState = RedactedKeystrokeState()
    public private(set) var lastValidatedInput: ValidatedLiveViewInput?
    public private(set) var feedback: LiveViewActionFeedback?
    public private(set) var lastError: LiveViewDomainError?
    /// Non-sensitive last clamped viewport interaction point for visual reticle feedback (never stores text/keys).
    public private(set) var lastViewportInteractionPoint: (x: Double, y: Double)?
    /// Reference-counted held remote keys per session (completed key-downs not yet released).
    private var heldKeyCountsBySession: [String: [String: Int]] = [:]
    /// Reference-counted in-flight key-downs per session (for visibility in `activePressedKeys` before completion).
    private var inFlightKeyDownCountsBySession: [String: [String: Int]] = [:]
    /// Continuations awaiting in-flight key-downs to settle before revoking a session's control lease.
    private var inFlightKeyDownWaitersBySession: [String: [CheckedContinuation<Void, Never>]] = [:]
    /// Reference-counted `releaseControl()` operations per session (blocks new input during handoff).
    private var releasingControlCountBySession: [String: Int] = [:]
    /// Active uncancelled key-up recovery task per session so lease revocation always awaits key-up completion.
    private var keyUpRecoveryTaskBySession: [String: Task<Void, Never>] = [:]
    /// True while the currently selected session is draining in-flight keys and releasing its control lease.
    public var isReleasingControl: Bool {
        guard let sessionId = selectedSession?.sessionId else { return false }
        return (releasingControlCountBySession[sessionId] ?? 0) > 0
    }
    /// Per-session switch epoch incremented when switching away so in-flight key-downs send key-up after completing.
    private var sessionSwitchEpochBySession: [String: UInt64] = [:]
    public var activePressedKeys: Set<String> {
        guard let id = selectedSession?.sessionId else { return [] }
        var combined = Set<String>()
        for (key, count) in heldKeyCountsBySession[id] ?? [:] where count > 0 {
            combined.insert(key)
        }
        for (key, count) in inFlightKeyDownCountsBySession[id] ?? [:] where count > 0 {
            combined.insert(key)
        }
        return combined
    }

    /// Monotonic fence incremented synchronously by `emergencyStop()` so in-flight async calls can never overwrite it.
    private var emergencyStopGeneration: UInt64 = 0
    /// Per-session mutation epoch incremented on emergency stop and explicit local control transitions.
    private var sessionMutationEpoch: [String: UInt64] = [:]
    /// Sessions currently locked by an explicit local emergency stop until a post-stop explicit re-enable succeeds.
    private var emergencyStoppedSessionIds: Set<String> = []
    /// Reference-counted in-flight `emergencyStop` RPCs per session so overlapping stops stay locked until all finish.
    private var inFlightEmergencyStopCountBySession: [String: Int] = [:]
    private var loadGeneration: UInt64 = 0
    private var stableLoadStateBeforeLoading: LiveViewLoadState = .idle

    public init(
        client: any LiveViewClientProtocol,
        nowProvider: @escaping @Sendable () -> UInt64 = { UInt64(Date().timeIntervalSince1970 * 1000) }
    ) {
        self.client = client
        self.nowProvider = nowProvider
    }

    public var selectedSession: LiveViewSession? {
        if let selectedSessionId, let match = sessions.first(where: { $0.sessionId == selectedSessionId }) {
            return match
        }
        return sessions.first
    }

    /// Fail-closed overlay visibility: true whenever session is missing, curtain is not `.clear`,
    /// frame is redacted, or session is not actively `.streaming`.
    public var isCurtainOverlayVisible: Bool {
        guard let session = selectedSession else { return true }
        return !session.privacyCurtain.isClear
            || session.telemetry.frameRedacted
            || session.status != .streaming
    }

    public var activeCurtainReason: PrivacyCurtainReason {
        guard let session = selectedSession else { return .awaitingVerification }
        if let reason = session.privacyCurtain.engagedReason {
            return reason
        }
        if session.accessMode == .off {
            return .accessOff
        }
        return .awaitingVerification
    }

    public var hasActiveLocalControlLease: Bool {
        guard let session = selectedSession, !isCurtainOverlayVisible else { return false }
        return session.accessMode == .control
            && session.controlLease.holder == .localOperator
            && session.controlLease.isActive(at: nowProvider())
    }

    public var leaseRemainingSeconds: Int {
        selectedSession?.controlLease.remainingSeconds(at: nowProvider()) ?? 0
    }

    public func load() async {
        guard !Task.isCancelled else { return }
        loadGeneration &+= 1
        let expectedLoadGen = loadGeneration
        if case .loading = loadState {
            // Keep prior non-loading state across overlapping refreshes.
        } else {
            stableLoadStateBeforeLoading = loadState
        }
        loadState = .loading
        lastError = nil
        do {
            let loaded = try await client.listSessions()
            guard !Task.isCancelled, expectedLoadGen == loadGeneration else {
                if case .loading = loadState {
                    loadState = stableLoadStateBeforeLoading
                }
                return
            }
            let previousSelectedId = selectedSessionId
            // Always preserve fail-closed Emergency Stop locks regardless of when refresh started.
            let merged = loaded.map { enforcedSessionIfEmergencyStopped($0) }
            sessions = merged
            if let currentId = selectedSessionId, sessions.contains(where: { $0.sessionId == currentId }) {
                selectedSessionId = currentId
            } else {
                selectedSessionId = sessions.first?.sessionId
            }
            if selectedSessionId != previousSelectedId {
                // Automatic fallback to another session MUST wipe buffered secure text so it never crosses sessions.
                wipePendingSecureText()
                lastViewportInteractionPoint = nil
                if let previousSelectedId {
                    sessionSwitchEpochBySession[previousSelectedId, default: 0] &+= 1
                    releaseHeldSessionKeysBestEffort(sessionId: previousSelectedId)
                }
            }
            if isCurtainOverlayVisible {
                wipePendingSecureText()
            }
            stableLoadStateBeforeLoading = .loaded
            loadState = .loaded
        } catch is CancellationError {
            if case .loading = loadState {
                loadState = stableLoadStateBeforeLoading
            }
            return
        } catch let error as LiveViewDomainError {
            guard !Task.isCancelled, expectedLoadGen == loadGeneration else {
                if case .loading = loadState {
                    loadState = stableLoadStateBeforeLoading
                }
                return
            }
            handleDomainError(error, updateLoadState: true)
            stableLoadStateBeforeLoading = loadState
        } catch {
            guard !Task.isCancelled, expectedLoadGen == loadGeneration else {
                if case .loading = loadState {
                    loadState = stableLoadStateBeforeLoading
                }
                return
            }
            loadState = .failed(error.localizedDescription)
            stableLoadStateBeforeLoading = loadState
        }
    }

    public func selectSession(_ sessionId: String) {
        guard sessions.contains(where: { $0.sessionId == sessionId }) else { return }
        let previousSelectedId = selectedSessionId
        if previousSelectedId != sessionId {
            // Always wipe ephemeral secure text on session switch so input can never cross sessions.
            wipePendingSecureText()
            lastViewportInteractionPoint = nil
            if let previousSelectedId {
                // Increment switch epoch so any still-in-flight key-down sends key-up AFTER completing (never up->down).
                sessionSwitchEpochBySession[previousSelectedId, default: 0] &+= 1
                releaseHeldSessionKeysBestEffort(sessionId: previousSelectedId)
            }
        }
        selectedSessionId = sessionId
        lastValidatedInput = nil
        lastError = nil
        if isCurtainOverlayVisible {
            wipePendingSecureText()
        }
    }

    public func takeControl(ttlMs: UInt64 = 60_000) async {
        guard let sessionId = selectedSession?.sessionId else { return }
        guard !isSessionEmergencyStopped(sessionId) else {
            handleDomainError(.accessModeDenied(sessionId: sessionId, mode: .off), updateLoadState: false)
            return
        }
        let startEpoch = sessionMutationEpoch[sessionId, default: 0]
        lastError = nil
        do {
            let updated = try await client.acquireControl(
                sessionId: sessionId,
                nowMs: nowProvider(),
                ttlMs: ttlMs
            )
            guard !Task.isCancelled,
                  sessionMutationEpoch[sessionId, default: 0] == startEpoch,
                  !isSessionEmergencyStopped(sessionId)
            else { return }
            replaceLocalSession(updated)
            feedback = LiveViewActionFeedback(message: "Control lease granted.", tone: .success)
        } catch is CancellationError {
            return
        } catch let error as LiveViewDomainError {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return }
            handleDomainError(error, updateLoadState: isOfflineError(error))
        } catch {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return }
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    public func releaseControl() async {
        guard let sessionId = selectedSession?.sessionId else { return }
        let startEpoch = sessionMutationEpoch[sessionId, default: 0]
        lastError = nil

        releasingControlCountBySession[sessionId, default: 0] += 1
        defer {
            let next = (releasingControlCountBySession[sessionId] ?? 1) - 1
            if next <= 0 {
                releasingControlCountBySession.removeValue(forKey: sessionId)
            } else {
                releasingControlCountBySession[sessionId] = next
            }
        }

        // Wait for any accepted/in-flight key-downs on this session to settle BEFORE sending key-ups and revoking the lease.
        sessionSwitchEpochBySession[sessionId, default: 0] &+= 1
        await drainInFlightKeyDowns(for: sessionId)
        guard sessionMutationEpoch[sessionId, default: 0] == startEpoch,
              !isSessionEmergencyStopped(sessionId)
        else { return }

        // Release any locally tracked held keys (awaiting uncancelled recovery if cancelled) BEFORE revoking the control lease.
        await releaseHeldKeysIfNeeded(sessionId: sessionId)
        if let pendingRecovery = keyUpRecoveryTaskBySession[sessionId] {
            await pendingRecovery.value
        }
        guard !Task.isCancelled,
              sessionMutationEpoch[sessionId, default: 0] == startEpoch,
              !isSessionEmergencyStopped(sessionId)
        else { return }
        let remainingHeldKeys = heldKeyCountsBySession[sessionId]?.values.reduce(0, +) ?? 0
        guard remainingHeldKeys == 0 else {
            feedback = LiveViewActionFeedback(
                message: "Could not release held remote keys before releasing control; control lease kept active to prevent stuck keys.",
                tone: .danger
            )
            return
        }

        do {
            let updated = try await client.releaseControl(sessionId: sessionId)
            guard !Task.isCancelled,
                  sessionMutationEpoch[sessionId, default: 0] == startEpoch
            else { return }
            replaceLocalSession(updated)
            lastViewportInteractionPoint = nil
            feedback = LiveViewActionFeedback(message: "Control lease released.", tone: .neutral)
        } catch is CancellationError {
            return
        } catch let error as LiveViewDomainError {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return }
            handleDomainError(error, updateLoadState: isOfflineError(error))
        } catch {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return }
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    /// Immediately wipes ephemeral input, revokes control, disables live access, and engages `.accessOff` curtain.
    /// Increments monotonic emergency-stop epochs synchronously so any in-flight async response is deterministically dropped.
    public func emergencyStop() async {
        wipePendingSecureText()
        lastValidatedInput = nil
        lastViewportInteractionPoint = nil
        guard let sessionId = selectedSession?.sessionId else { return }
        heldKeyCountsBySession[sessionId]?.removeAll()
        inFlightKeyDownCountsBySession[sessionId]?.removeAll()
        resumeInFlightKeyDownWaiters(for: sessionId)
        lastError = nil

        emergencyStopGeneration &+= 1
        sessionMutationEpoch[sessionId, default: 0] &+= 1
        let stopEpoch = sessionMutationEpoch[sessionId, default: 0]
        emergencyStoppedSessionIds.insert(sessionId)
        inFlightEmergencyStopCountBySession[sessionId, default: 0] += 1
        defer {
            let nextCount = (inFlightEmergencyStopCountBySession[sessionId] ?? 1) - 1
            if nextCount <= 0 {
                inFlightEmergencyStopCountBySession.removeValue(forKey: sessionId)
            } else {
                inFlightEmergencyStopCountBySession[sessionId] = nextCount
            }
        }

        // Fail closed locally first so UI blocks immediately even if transport fails or races.
        if var local = selectedSession {
            local.controlLease = .none
            local.accessMode = .off
            local.privacyCurtain = .engaged(reason: .accessOff)
            local.telemetry.frameRedacted = true
            replaceLocalSession(local)
        }
        feedback = LiveViewActionFeedback(
            message: "Emergency Stop engaged. Control revoked and live access turned off.",
            tone: .danger
        )

        do {
            let updated = try await client.emergencyStop(sessionId: sessionId)
            guard sessionMutationEpoch[sessionId, default: 0] == stopEpoch else { return }
            var enforced = updated
            enforced.controlLease = .none
            enforced.accessMode = .off
            enforced.privacyCurtain = .engaged(reason: .accessOff)
            enforced.telemetry.frameRedacted = true
            replaceLocalSession(enforced)
        } catch is CancellationError {
            return
        } catch let error as LiveViewDomainError {
            handleDomainError(error, updateLoadState: false)
        } catch {
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    @discardableResult
    public func dispatchTap(x: Double, y: Double) async -> ValidatedLiveViewInput? {
        let validated = await dispatchAction(.tap(x: x, y: y), successLabel: "Dispatched tap.")
        if case .tap(let cx, let cy)? = validated?.clampedAction {
            lastViewportInteractionPoint = (cx, cy)
        }
        return validated
    }

    @discardableResult
    public func dispatchScroll(x: Double, y: Double, deltaX: Double, deltaY: Double) async -> ValidatedLiveViewInput? {
        let validated = await dispatchAction(
            .scroll(x: x, y: y, deltaX: deltaX, deltaY: deltaY),
            successLabel: "Dispatched scroll."
        )
        if case .scroll(let cx, let cy, _, _)? = validated?.clampedAction {
            lastViewportInteractionPoint = (cx, cy)
        }
        return validated
    }

    @discardableResult
    public func sendRedactedTextInput() async -> ValidatedLiveViewInput? {
        let payload = pendingSecureText
        wipePendingSecureText()
        let byteCount = payload.utf8.count
        let validated = await dispatchAction(
            .textInput(text: payload),
            successLabel: "Sent \(byteCount) bytes redacted"
        )
        if validated != nil {
            keystrokeState.dispatchedCount += 1
            keystrokeState.lastPayloadByteCount = byteCount
            keystrokeState.lastDispatchedAtMs = nowProvider()
            keystrokeState.isMasked = true
        }
        return validated
    }

    /// Sends a paired key-down followed by a guaranteed key-up pinned to the original session ID so remote
    /// modifier/action keys can never stick, invert order (up->down), or leak across sessions.
    @discardableResult
    public func sendRedactedKeyTap(key: String) async -> ValidatedLiveViewInput? {
        guard let targetSessionId = selectedSession?.sessionId else { return nil }
        guard validateLocalDispatchPreconditions(forSessionId: targetSessionId) != nil else { return nil }

        let startSwitchEpoch = sessionSwitchEpochBySession[targetSessionId, default: 0]
        incrementKeyCount(&inFlightKeyDownCountsBySession, sessionId: targetSessionId, key: key)
        let downOutcome = await dispatchActionOutcome(
            .keyPress(key: key, down: true),
            sessionId: targetSessionId,
            successLabel: "Sent \(key.utf8.count) bytes redacted"
        )
        switch downOutcome {
        case .rejected:
            decrementInFlightKeyDown(sessionId: targetSessionId, key: key)
            return nil
        case .cancelledAfterDispatch, .completedButStale:
            // Remote host accepted key-down (or may have before cancel): track held BEFORE waking releaseControl waiters,
            // so releaseControl flushes key-up synchronously while lease is still active!
            incrementKeyCount(&heldKeyCountsBySession, sessionId: targetSessionId, key: key)
            let hasReleaseWaiter = !(inFlightKeyDownWaitersBySession[targetSessionId]?.isEmpty ?? true)
            decrementInFlightKeyDown(sessionId: targetSessionId, key: key)
            if isSessionEmergencyStopped(targetSessionId) {
                decrementKeyCount(&heldKeyCountsBySession, sessionId: targetSessionId, key: key)
            } else if !hasReleaseWaiter {
                scheduleBestEffortKeyUp(sessionId: targetSessionId, key: key)
            }
            return nil
        case .dispatched(let downResult):
            // Mark held BEFORE decrementing in-flight count so any awaiting releaseControl() sees the held key!
            incrementKeyCount(&heldKeyCountsBySession, sessionId: targetSessionId, key: key)
            let sessionSwitched = selectedSession?.sessionId != targetSessionId
                || sessionSwitchEpochBySession[targetSessionId, default: 0] != startSwitchEpoch
            let hasReleaseWaiter = !(inFlightKeyDownWaitersBySession[targetSessionId]?.isEmpty ?? true)
            decrementInFlightKeyDown(sessionId: targetSessionId, key: key)

            keystrokeState.dispatchedCount += 1
            keystrokeState.lastPayloadByteCount = key.utf8.count
            keystrokeState.lastDispatchedAtMs = nowProvider()
            keystrokeState.isMasked = true

            if hasReleaseWaiter {
                // releaseControl() was waiting for this key-down and will synchronously send key-up before revoking the lease.
                return downResult
            }
            if Task.isCancelled || sessionSwitched {
                // Always send key-up AFTER key-down completed (never before), pinned to targetSessionId.
                scheduleBestEffortKeyUp(sessionId: targetSessionId, key: key)
                return downResult
            }
            let upOutcome = await dispatchActionOutcome(
                .keyPress(key: key, down: false),
                sessionId: targetSessionId,
                successLabel: "Sent \(key.utf8.count) bytes redacted"
            )
            switch upOutcome {
            case .dispatched(let upResult):
                decrementKeyCount(&heldKeyCountsBySession, sessionId: targetSessionId, key: key)
                keystrokeState.dispatchedCount += 1
                keystrokeState.lastPayloadByteCount = key.utf8.count
                keystrokeState.lastDispatchedAtMs = nowProvider()
                keystrokeState.isMasked = true
                return upResult
            case .cancelledAfterDispatch:
                // Keep held count intact until scheduleBestEffortKeyUp dispatches recovery key-up.
                scheduleBestEffortKeyUp(sessionId: targetSessionId, key: key)
                return downResult
            case .completedButStale:
                decrementKeyCount(&heldKeyCountsBySession, sessionId: targetSessionId, key: key)
                return downResult
            case .rejected(let terminal):
                if terminal || isSessionEmergencyStopped(targetSessionId) {
                    decrementKeyCount(&heldKeyCountsBySession, sessionId: targetSessionId, key: key)
                }
                return downResult
            }
        }
    }

    @discardableResult
    public func sendRedactedKeyPress(key: String, down: Bool = true) async -> ValidatedLiveViewInput? {
        guard let targetSessionId = selectedSession?.sessionId else { return nil }
        guard validateLocalDispatchPreconditions(forSessionId: targetSessionId) != nil else { return nil }

        let byteCount = key.utf8.count
        let startSwitchEpoch = sessionSwitchEpochBySession[targetSessionId, default: 0]
        if down {
            incrementKeyCount(&inFlightKeyDownCountsBySession, sessionId: targetSessionId, key: key)
        }
        let outcome = await dispatchActionOutcome(
            .keyPress(key: key, down: down),
            sessionId: targetSessionId,
            successLabel: "Sent \(byteCount) bytes redacted"
        )
        switch outcome {
        case .dispatched(let validated):
            if down {
                incrementKeyCount(&heldKeyCountsBySession, sessionId: targetSessionId, key: key)
                let hasReleaseWaiter = !(inFlightKeyDownWaitersBySession[targetSessionId]?.isEmpty ?? true)
                decrementInFlightKeyDown(sessionId: targetSessionId, key: key)
                if !hasReleaseWaiter && (selectedSession?.sessionId != targetSessionId
                    || sessionSwitchEpochBySession[targetSessionId, default: 0] != startSwitchEpoch)
                {
                    scheduleBestEffortKeyUp(sessionId: targetSessionId, key: key)
                }
            } else {
                decrementKeyCount(&heldKeyCountsBySession, sessionId: targetSessionId, key: key)
            }
            keystrokeState.dispatchedCount += 1
            keystrokeState.lastPayloadByteCount = byteCount
            keystrokeState.lastDispatchedAtMs = nowProvider()
            keystrokeState.isMasked = true
            return validated
        case .cancelledAfterDispatch, .completedButStale:
            if down {
                incrementKeyCount(&heldKeyCountsBySession, sessionId: targetSessionId, key: key)
                decrementInFlightKeyDown(sessionId: targetSessionId, key: key)
            }
            if !isSessionEmergencyStopped(targetSessionId) {
                scheduleBestEffortKeyUp(sessionId: targetSessionId, key: key)
            }
            return nil
        case .rejected:
            if down {
                decrementInFlightKeyDown(sessionId: targetSessionId, key: key)
            }
            return nil
        }
    }

    @discardableResult
    public func navigateHistory(back: Bool) async -> ValidatedLiveViewInput? {
        await dispatchAction(
            .historyNavigate(back: back),
            successLabel: back ? "Navigated back." : "Navigated forward."
        )
    }

    public func updatePrivacyCurtain(_ state: PrivacyCurtainState) async {
        guard let sessionId = selectedSession?.sessionId else { return }
        if !state.isClear {
            wipePendingSecureText()
            lastValidatedInput = nil
            heldKeyCountsBySession[sessionId]?.removeAll()
        }
        let startEpoch = sessionMutationEpoch[sessionId, default: 0]
        lastError = nil
        do {
            let updated = try await client.setPrivacyCurtain(sessionId: sessionId, state: state)
            guard !Task.isCancelled,
                  sessionMutationEpoch[sessionId, default: 0] == startEpoch
            else { return }
            replaceLocalSession(updated)
            if !updated.privacyCurtain.isClear || updated.telemetry.frameRedacted {
                wipePendingSecureText()
            }
        } catch is CancellationError {
            return
        } catch let error as LiveViewDomainError {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return }
            handleDomainError(error, updateLoadState: isOfflineError(error))
        } catch {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return }
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    public func updateAccessMode(_ mode: LiveViewAccessMode) async {
        guard let sessionId = selectedSession?.sessionId else { return }
        if mode == .off {
            wipePendingSecureText()
            lastValidatedInput = nil
            heldKeyCountsBySession[sessionId]?.removeAll()
        }
        if mode != .off && isEmergencyStopInFlight(for: sessionId) {
            return
        }
        let startEpoch = sessionMutationEpoch[sessionId, default: 0]
        lastError = nil
        do {
            let updated = try await client.setAccessMode(sessionId: sessionId, mode: mode)
            guard !Task.isCancelled,
                  sessionMutationEpoch[sessionId, default: 0] == startEpoch,
                  !isEmergencyStopInFlight(for: sessionId)
            else { return }
            if updated.accessMode != .off {
                emergencyStoppedSessionIds.remove(sessionId)
            }
            replaceLocalSession(updated)
            if !updated.privacyCurtain.isClear || updated.telemetry.frameRedacted {
                wipePendingSecureText()
            }
        } catch is CancellationError {
            return
        } catch let error as LiveViewDomainError {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return }
            handleDomainError(error, updateLoadState: isOfflineError(error))
        } catch {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return }
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    public func ingestTelemetry(_ frame: LiveViewFrameTelemetryInput) async {
        guard let sessionId = selectedSession?.sessionId else { return }
        guard !isSessionEmergencyStopped(sessionId) else { return }
        let startEpoch = sessionMutationEpoch[sessionId, default: 0]
        lastError = nil
        do {
            let updated = try await client.ingestFrameTelemetry(sessionId: sessionId, frame: frame)
            guard !Task.isCancelled,
                  sessionMutationEpoch[sessionId, default: 0] == startEpoch,
                  !isSessionEmergencyStopped(sessionId)
            else { return }
            replaceLocalSession(updated)
            if !updated.privacyCurtain.isClear || updated.telemetry.frameRedacted {
                wipePendingSecureText()
                heldKeyCountsBySession[sessionId]?.removeAll()
            }
        } catch is CancellationError {
            return
        } catch let error as LiveViewDomainError {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return }
            handleDomainError(error, updateLoadState: isOfflineError(error))
        } catch {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return }
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    private enum DispatchOutcome {
        case dispatched(ValidatedLiveViewInput)
        case completedButStale(ValidatedLiveViewInput)
        case cancelledAfterDispatch
        case rejected(terminal: Bool)
    }

    private func isTerminalKeyReleaseError(_ error: LiveViewDomainError?) -> Bool {
        guard let error else { return false }
        switch error {
        case .sessionInactive, .sessionNotFound, .accessModeDenied, .leaseExpired, .controlLeaseRequired:
            return true
        default:
            return false
        }
    }

    private func totalInFlightKeyDowns(for sessionId: String) -> Int {
        (inFlightKeyDownCountsBySession[sessionId]?.values ?? [:].values).reduce(0, +)
    }

    private func decrementInFlightKeyDown(sessionId: String, key: String) {
        decrementKeyCount(&inFlightKeyDownCountsBySession, sessionId: sessionId, key: key)
        if totalInFlightKeyDowns(for: sessionId) == 0 {
            resumeInFlightKeyDownWaiters(for: sessionId)
        }
    }

    private func resumeInFlightKeyDownWaiters(for sessionId: String) {
        guard let waiters = inFlightKeyDownWaitersBySession.removeValue(forKey: sessionId), !waiters.isEmpty else {
            return
        }
        for waiter in waiters {
            waiter.resume()
        }
    }

    private func drainInFlightKeyDowns(for sessionId: String) async {
        guard totalInFlightKeyDowns(for: sessionId) > 0 else { return }
        await withCheckedContinuation { continuation in
            if totalInFlightKeyDowns(for: sessionId) == 0 {
                continuation.resume()
            } else {
                inFlightKeyDownWaitersBySession[sessionId, default: []].append(continuation)
            }
        }
    }

    private func isEmergencyStopInFlight(for sessionId: String) -> Bool {
        (inFlightEmergencyStopCountBySession[sessionId] ?? 0) > 0
    }

    private func isSessionEmergencyStopped(_ sessionId: String) -> Bool {
        emergencyStoppedSessionIds.contains(sessionId) || isEmergencyStopInFlight(for: sessionId)
    }

    private func incrementKeyCount(_ map: inout [String: [String: Int]], sessionId: String, key: String) {
        map[sessionId, default: [:]][key, default: 0] += 1
    }

    @discardableResult
    private func decrementKeyCount(_ map: inout [String: [String: Int]], sessionId: String, key: String) -> Bool {
        guard let current = map[sessionId]?[key], current > 0 else { return false }
        if current == 1 {
            map[sessionId]?.removeValue(forKey: key)
        } else {
            map[sessionId]?[key] = current - 1
        }
        return true
    }

    private func scheduleBestEffortKeyUp(sessionId: String, key: String) {
        guard (heldKeyCountsBySession[sessionId]?[key] ?? 0) > 0 else { return }
        let client = self.client
        let nowMs = self.nowProvider()
        Task { @MainActor [weak self] in
            do {
                _ = try await client.dispatchInput(
                    sessionId: sessionId,
                    action: .keyPress(key: key, down: false),
                    nowMs: nowMs
                )
                guard let self else { return }
                self.decrementKeyCount(&self.heldKeyCountsBySession, sessionId: sessionId, key: key)
            } catch is CancellationError {
                // Keep key tracked so a later release/stop can still clean up.
            } catch let error as LiveViewDomainError {
                guard let self else { return }
                switch error {
                case .sessionInactive, .sessionNotFound, .accessModeDenied, .leaseExpired, .controlLeaseRequired:
                    self.decrementKeyCount(&self.heldKeyCountsBySession, sessionId: sessionId, key: key)
                default:
                    self.handleDomainError(error, updateLoadState: false)
                }
            } catch {
                guard let self else { return }
                self.feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
            }
        }
    }

    private func releaseHeldSessionKeysBestEffort(sessionId: String) {
        guard let counts = heldKeyCountsBySession[sessionId], !counts.isEmpty else { return }
        for (key, count) in counts.sorted(by: { $0.key < $1.key }) where count > 0 {
            for _ in 0..<count {
                scheduleBestEffortKeyUp(sessionId: sessionId, key: key)
            }
        }
    }

    private func releaseHeldKeysUncancelled(sessionId: String) async {
        if let existing = keyUpRecoveryTaskBySession[sessionId] {
            await existing.value
            return
        }
        let recoveryTask = Task { @MainActor [weak self] in
            guard let self else { return }
            defer { self.keyUpRecoveryTaskBySession.removeValue(forKey: sessionId) }
            while let counts = self.heldKeyCountsBySession[sessionId],
                  !counts.isEmpty,
                  !self.isSessionEmergencyStopped(sessionId)
            {
                var progressed = false
                for (key, count) in counts.sorted(by: { $0.key < $1.key }) where count > 0 {
                    for _ in 0..<count {
                        if self.isSessionEmergencyStopped(sessionId) {
                            self.heldKeyCountsBySession[sessionId]?.removeAll()
                            return
                        }
                        do {
                            _ = try await self.client.dispatchInput(
                                sessionId: sessionId,
                                action: .keyPress(key: key, down: false),
                                nowMs: self.nowProvider()
                            )
                            self.decrementKeyCount(&self.heldKeyCountsBySession, sessionId: sessionId, key: key)
                            progressed = true
                        } catch is CancellationError {
                            // Uncancelled recovery task should not fail with CancellationError; stop looping if client forces it.
                            return
                        } catch let error as LiveViewDomainError {
                            switch error {
                            case .sessionInactive, .sessionNotFound, .accessModeDenied, .leaseExpired, .controlLeaseRequired:
                                self.decrementKeyCount(&self.heldKeyCountsBySession, sessionId: sessionId, key: key)
                                progressed = true
                                if case .leaseExpired = error { return }
                            default:
                                self.handleDomainError(error, updateLoadState: false)
                                return
                            }
                        } catch {
                            self.feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
                            return
                        }
                    }
                }
                if !progressed { return }
            }
        }
        keyUpRecoveryTaskBySession[sessionId] = recoveryTask
        await recoveryTask.value
    }

    private func releaseHeldKeysIfNeeded(sessionId: String) async {
        // Bump switch epoch so any in-flight key-down sends its own key-up after finishing.
        sessionSwitchEpochBySession[sessionId, default: 0] &+= 1
        guard let counts = heldKeyCountsBySession[sessionId], !counts.isEmpty else { return }
        guard !isSessionEmergencyStopped(sessionId) else {
            heldKeyCountsBySession[sessionId]?.removeAll()
            return
        }
        for (key, count) in counts.sorted(by: { $0.key < $1.key }) where count > 0 {
            for _ in 0..<count {
                do {
                    _ = try await client.dispatchInput(
                        sessionId: sessionId,
                        action: .keyPress(key: key, down: false),
                        nowMs: nowProvider()
                    )
                    decrementKeyCount(&heldKeyCountsBySession, sessionId: sessionId, key: key)
                } catch is CancellationError {
                    // Await uncancelled key-up recovery BEFORE returning so lease revocation can never outrun key-up.
                    await releaseHeldKeysUncancelled(sessionId: sessionId)
                    return
                } catch let error as LiveViewDomainError {
                    if isTerminalKeyReleaseError(error) {
                        decrementKeyCount(&heldKeyCountsBySession, sessionId: sessionId, key: key)
                        if case .leaseExpired = error { return }
                    } else {
                        handleDomainError(error, updateLoadState: false)
                        return
                    }
                } catch {
                    feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
                    return
                }
            }
        }
    }

    private func validateLocalDispatchPreconditions(forSessionId sessionId: String?) -> (session: LiveViewSession, nowMs: UInt64)? {
        guard let sessionId, let session = sessions.first(where: { $0.sessionId == sessionId }) else { return nil }
        let nowMs = nowProvider()

        if isSessionEmergencyStopped(sessionId) {
            handleDomainError(.accessModeDenied(sessionId: sessionId, mode: .off), updateLoadState: false)
            return nil
        }
        if (releasingControlCountBySession[sessionId] ?? 0) > 0 {
            handleDomainError(.controlLeaseRequired(sessionId: sessionId, holder: .none), updateLoadState: false)
            return nil
        }
        if session.status != .streaming {
            handleDomainError(.sessionInactive(sessionId: sessionId), updateLoadState: false)
            return nil
        }
        if session.accessMode != .control {
            handleDomainError(.accessModeDenied(sessionId: sessionId, mode: session.accessMode), updateLoadState: false)
            return nil
        }
        let sessionCurtainVisible = !session.privacyCurtain.isClear || session.telemetry.frameRedacted || session.status != .streaming
        if sessionCurtainVisible {
            let reason = session.privacyCurtain.engagedReason ?? (session.accessMode == .off ? .accessOff : .awaitingVerification)
            handleDomainError(.privacyCurtainActive(sessionId: sessionId, reason: reason), updateLoadState: false)
            return nil
        }
        guard session.controlLease.holder == .localOperator else {
            handleDomainError(.controlLeaseRequired(sessionId: sessionId, holder: session.controlLease.holder), updateLoadState: false)
            return nil
        }
        guard let leaseId = session.controlLease.leaseId,
              !leaseId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else {
            handleDomainError(.controlLeaseRequired(sessionId: sessionId, holder: .none), updateLoadState: false)
            return nil
        }
        if !session.controlLease.isActive(at: nowMs) {
            var expiredSession = session
            expiredSession.controlLease = .none
            replaceLocalSession(expiredSession)
            heldKeyCountsBySession[sessionId]?.removeAll()
            handleDomainError(.leaseExpired(sessionId: sessionId), updateLoadState: false)
            return nil
        }
        return (session, nowMs)
    }

    private func dispatchAction(
        _ action: LiveViewInputAction,
        successLabel: String
    ) async -> ValidatedLiveViewInput? {
        if case .dispatched(let validated) = await dispatchActionOutcome(
            action,
            sessionId: selectedSession?.sessionId,
            successLabel: successLabel
        ) {
            return validated
        }
        return nil
    }

    private func dispatchActionOutcome(
        _ action: LiveViewInputAction,
        sessionId explicitSessionId: String?,
        successLabel: String
    ) async -> DispatchOutcome {
        guard let checked = validateLocalDispatchPreconditions(forSessionId: explicitSessionId) else {
            return .rejected(terminal: isTerminalKeyReleaseError(lastError))
        }
        let sessionId = checked.session.sessionId
        let nowMs = checked.nowMs
        let startEpoch = sessionMutationEpoch[sessionId, default: 0]
        lastError = nil
        do {
            let validated = try await client.dispatchInput(
                sessionId: sessionId,
                action: action,
                nowMs: nowMs
            )
            if Task.isCancelled {
                return .cancelledAfterDispatch
            }
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch,
                  !isSessionEmergencyStopped(sessionId)
            else { return .completedButStale(validated) }
            lastValidatedInput = isSensitiveInput(action) ? nil : validated
            feedback = LiveViewActionFeedback(message: successLabel, tone: .success)
            return .dispatched(validated)
        } catch is CancellationError {
            return .cancelledAfterDispatch
        } catch let error as LiveViewDomainError {
            let terminal = isTerminalKeyReleaseError(error)
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return .rejected(terminal: terminal) }
            if case .leaseExpired = error, var local = sessions.first(where: { $0.sessionId == sessionId }) {
                local.controlLease = .none
                replaceLocalSession(local)
                heldKeyCountsBySession[sessionId]?.removeAll()
            }
            handleDomainError(error, updateLoadState: isOfflineError(error))
            return .rejected(terminal: terminal)
        } catch {
            guard sessionMutationEpoch[sessionId, default: 0] == startEpoch else { return .rejected(terminal: false) }
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
            return .rejected(terminal: false)
        }
    }

    private func isSensitiveInput(_ action: LiveViewInputAction) -> Bool {
        switch action {
        case .textInput, .keyPress:
            return true
        case .tap, .pointerMove, .pointerDown, .pointerUp, .scroll, .swipe, .historyNavigate:
            return false
        }
    }

    private func wipePendingSecureText() {
        if !pendingSecureText.isEmpty {
            pendingSecureText = ""
        }
    }

    private func enforcedSessionIfEmergencyStopped(_ session: LiveViewSession) -> LiveViewSession {
        guard isSessionEmergencyStopped(session.sessionId) else {
            return session
        }
        var enforced = session
        enforced.controlLease = .none
        enforced.accessMode = .off
        enforced.privacyCurtain = .engaged(reason: .accessOff)
        enforced.telemetry.frameRedacted = true
        return enforced
    }

    private func replaceLocalSession(_ session: LiveViewSession) {
        let enforced = enforcedSessionIfEmergencyStopped(session)
        if let index = sessions.firstIndex(where: { $0.sessionId == enforced.sessionId }) {
            sessions[index] = enforced
        } else {
            sessions.append(enforced)
        }
    }

    private func isOfflineError(_ error: LiveViewDomainError) -> Bool {
        if case .offline = error { return true }
        return false
    }

    private func handleDomainError(_ error: LiveViewDomainError, updateLoadState: Bool) {
        lastError = error
        if case .offline(let reason) = error {
            if updateLoadState { loadState = .offline(reason) }
            feedback = LiveViewActionFeedback(message: reason, tone: .warning)
        } else {
            if updateLoadState { loadState = .failed(error.localizedDescription) }
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }
}
