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
        loadState = .loading
        lastError = nil
        do {
            let loaded = try await client.listSessions()
            sessions = loaded
            if let currentId = selectedSessionId, loaded.contains(where: { $0.sessionId == currentId }) {
                selectedSessionId = currentId
            } else {
                selectedSessionId = loaded.first?.sessionId
            }
            if isCurtainOverlayVisible {
                wipePendingSecureText()
            }
            loadState = .loaded
        } catch let error as LiveViewDomainError {
            handleDomainError(error, updateLoadState: true)
        } catch {
            loadState = .failed(error.localizedDescription)
        }
    }

    public func selectSession(_ sessionId: String) {
        guard sessions.contains(where: { $0.sessionId == sessionId }) else { return }
        selectedSessionId = sessionId
        lastValidatedInput = nil
        lastError = nil
        if isCurtainOverlayVisible {
            wipePendingSecureText()
        }
    }

    public func takeControl(ttlMs: UInt64 = 60_000) async {
        guard let sessionId = selectedSession?.sessionId else { return }
        lastError = nil
        do {
            let updated = try await client.acquireControl(
                sessionId: sessionId,
                nowMs: nowProvider(),
                ttlMs: ttlMs
            )
            replaceLocalSession(updated)
            feedback = LiveViewActionFeedback(message: "Control lease granted.", tone: .success)
        } catch let error as LiveViewDomainError {
            handleDomainError(error, updateLoadState: isOfflineError(error))
        } catch {
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    public func releaseControl() async {
        guard let sessionId = selectedSession?.sessionId else { return }
        lastError = nil
        do {
            let updated = try await client.releaseControl(sessionId: sessionId)
            replaceLocalSession(updated)
            feedback = LiveViewActionFeedback(message: "Control lease released.", tone: .neutral)
        } catch let error as LiveViewDomainError {
            handleDomainError(error, updateLoadState: isOfflineError(error))
        } catch {
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    /// Immediately wipes ephemeral input, revokes control, disables live access, and engages `.accessOff` curtain.
    public func emergencyStop() async {
        wipePendingSecureText()
        lastValidatedInput = nil
        guard let sessionId = selectedSession?.sessionId else { return }
        lastError = nil

        // Fail closed locally first so UI blocks immediately even if transport fails.
        if var local = selectedSession {
            local.controlLease = .none
            local.accessMode = .off
            local.privacyCurtain = .engaged(reason: .accessOff)
            local.telemetry.frameRedacted = true
            replaceLocalSession(local)
        }

        do {
            let updated = try await client.emergencyStop(sessionId: sessionId)
            replaceLocalSession(updated)
            feedback = LiveViewActionFeedback(
                message: "Emergency Stop engaged. Control revoked and live access turned off.",
                tone: .danger
            )
        } catch let error as LiveViewDomainError {
            handleDomainError(error, updateLoadState: false)
        } catch {
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    @discardableResult
    public func dispatchTap(x: Double, y: Double) async -> ValidatedLiveViewInput? {
        await dispatchAction(.tap(x: x, y: y), successLabel: "Dispatched tap.")
    }

    @discardableResult
    public func dispatchScroll(x: Double, y: Double, deltaX: Double, deltaY: Double) async -> ValidatedLiveViewInput? {
        await dispatchAction(
            .scroll(x: x, y: y, deltaX: deltaX, deltaY: deltaY),
            successLabel: "Dispatched scroll."
        )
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

    @discardableResult
    public func sendRedactedKeyPress(key: String, down: Bool = true) async -> ValidatedLiveViewInput? {
        let byteCount = key.utf8.count
        let validated = await dispatchAction(
            .keyPress(key: key, down: down),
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

    @discardableResult
    public func navigateHistory(back: Bool) async -> ValidatedLiveViewInput? {
        await dispatchAction(
            .historyNavigate(back: back),
            successLabel: back ? "Navigated back." : "Navigated forward."
        )
    }

    public func updatePrivacyCurtain(_ state: PrivacyCurtainState) async {
        if !state.isClear {
            wipePendingSecureText()
            lastValidatedInput = nil
        }
        guard let sessionId = selectedSession?.sessionId else { return }
        lastError = nil
        do {
            let updated = try await client.setPrivacyCurtain(sessionId: sessionId, state: state)
            replaceLocalSession(updated)
            if !updated.privacyCurtain.isClear || updated.telemetry.frameRedacted {
                wipePendingSecureText()
            }
        } catch let error as LiveViewDomainError {
            handleDomainError(error, updateLoadState: isOfflineError(error))
        } catch {
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    public func updateAccessMode(_ mode: LiveViewAccessMode) async {
        if mode == .off {
            wipePendingSecureText()
            lastValidatedInput = nil
        }
        guard let sessionId = selectedSession?.sessionId else { return }
        lastError = nil
        do {
            let updated = try await client.setAccessMode(sessionId: sessionId, mode: mode)
            replaceLocalSession(updated)
            if !updated.privacyCurtain.isClear || updated.telemetry.frameRedacted {
                wipePendingSecureText()
            }
        } catch let error as LiveViewDomainError {
            handleDomainError(error, updateLoadState: isOfflineError(error))
        } catch {
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    public func ingestTelemetry(_ frame: LiveViewFrameTelemetryInput) async {
        guard let sessionId = selectedSession?.sessionId else { return }
        lastError = nil
        do {
            let updated = try await client.ingestFrameTelemetry(sessionId: sessionId, frame: frame)
            replaceLocalSession(updated)
            if !updated.privacyCurtain.isClear || updated.telemetry.frameRedacted {
                wipePendingSecureText()
            }
        } catch let error as LiveViewDomainError {
            handleDomainError(error, updateLoadState: isOfflineError(error))
        } catch {
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
        }
    }

    private func dispatchAction(
        _ action: LiveViewInputAction,
        successLabel: String
    ) async -> ValidatedLiveViewInput? {
        guard let sessionId = selectedSession?.sessionId else { return nil }
        lastError = nil
        do {
            let validated = try await client.dispatchInput(
                sessionId: sessionId,
                action: action,
                nowMs: nowProvider()
            )
            lastValidatedInput = isSensitiveInput(action) ? nil : validated
            feedback = LiveViewActionFeedback(message: successLabel, tone: .success)
            return validated
        } catch let error as LiveViewDomainError {
            if case .leaseExpired = error, var local = selectedSession {
                local.controlLease = .none
                replaceLocalSession(local)
            }
            handleDomainError(error, updateLoadState: isOfflineError(error))
            return nil
        } catch {
            feedback = LiveViewActionFeedback(message: error.localizedDescription, tone: .danger)
            return nil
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

    private func replaceLocalSession(_ session: LiveViewSession) {
        if let index = sessions.firstIndex(where: { $0.sessionId == session.sessionId }) {
            sessions[index] = session
        } else {
            sessions.append(session)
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
