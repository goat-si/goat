import Foundation
import Observation

@Observable
@MainActor
public final class TerminalViewModel {
    private enum SessionOperationKind {
        case input(payload: String, restoreDraft: String?)
        case clearScrollback
        case reconnect
    }

    private struct QueuedSessionOperation {
        let kind: SessionOperationKind
        let continuation: CheckedContinuation<Void, Never>
    }

    public let threadID: String?
    public let client: any GoatCoreClientProtocol
    public let ansiCache = TerminalAnsiParseCache()

    public var commandInput: String = ""
    public var pendingKillSessionID: String?
    public var isCtrlModifierActive: Bool = false
    public var isLineWrappingEnabled: Bool = true
    public private(set) var loadState: TerminalLoadState = .idle
    public private(set) var isSendingInput: Bool = false
    public private(set) var isReconnecting: Bool = false
    public private(set) var bannerMessage: String?
    public private(set) var lastCopiedText: String?
    public private(set) var userInputSequence: UInt64 = 0

    private var loadGeneration: UInt64 = 0
    private var pendingOperationsBySession: [String: [QueuedSessionOperation]] = [:]
    private var drainingSessionIDs: Set<String> = []
    private var activeInputOperations: Int = 0

    internal var pendingInputCount: Int {
        pendingOperationsBySession.values.reduce(0) { partial, ops in
            partial + ops.reduce(0) { count, op in
                if case .input = op.kind { return count + 1 }
                return count
            }
        }
    }

    public init(threadID: String? = nil, client: any GoatCoreClientProtocol) {
        self.threadID = threadID
        self.client = client
    }

    public var snapshot: TerminalSnapshot? {
        if case .loaded(let snap) = loadState { return snap }
        return nil
    }

    public var sessions: [TerminalSessionItem] {
        snapshot?.sessions ?? []
    }

    public var activeSession: TerminalSessionItem? {
        guard let snap = snapshot else { return nil }
        if let activeID = snap.activeSessionID,
           let found = snap.sessions.first(where: { $0.sessionID == activeID }) {
            return found
        }
        return snap.sessions.first
    }

    public var showsDisconnectedBanner: Bool {
        guard let status = activeSession?.status else { return false }
        return status == .reconnecting || status == .error || status == .exited || status == .closed
    }

    public func load() async {
        loadGeneration &+= 1
        let gen = loadGeneration
        loadState = .loading
        bannerMessage = nil
        do {
            let next = try await client.loadTerminalSnapshot(threadID: threadID)
            guard gen == loadGeneration else { return }
            loadState = .loaded(Self.clampedSnapshot(next))
        } catch {
            guard gen == loadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func selectSession(_ sessionID: String) async {
        loadGeneration &+= 1
        let gen = loadGeneration
        bannerMessage = nil
        do {
            let next = try await client.selectTerminalSession(sessionID: sessionID)
            guard gen == loadGeneration else { return }
            loadState = .loaded(Self.clampedSnapshot(next))
        } catch {
            guard gen == loadGeneration else { return }
            bannerMessage = error.localizedDescription
        }
    }

    public func createSession(cwd: String? = nil, title: String? = nil) async {
        loadGeneration &+= 1
        let gen = loadGeneration
        bannerMessage = nil
        do {
            _ = try await client.createTerminalSession(threadID: threadID, cwd: cwd, title: title)
            let next = try await client.loadTerminalSnapshot(threadID: threadID)
            guard gen == loadGeneration else { return }
            loadState = .loaded(Self.clampedSnapshot(next))
        } catch {
            guard gen == loadGeneration else { return }
            bannerMessage = error.localizedDescription
        }
    }

    public func toggleCtrlModifier() {
        isCtrlModifierActive.toggle()
    }

    public func toggleLineWrapping() {
        isLineWrappingEnabled.toggle()
    }

    /// Submits the current shell input (including empty Enter `\r` for interactive PTY prompts)
    /// and applies the sticky Ctrl modifier when armed on a single ASCII key (including Ctrl+Space, Ctrl+?, Ctrl+-).
    public func submitCommand() async {
        guard let session = activeSession, session.status.isInteractive else { return }
        let draft = commandInput
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)

        let payload: String
        let restoreDraft: String?
        if isCtrlModifierActive {
            isCtrlModifierActive = false
            // Preserve a single Space (" ") for Ctrl+Space -> NUL before falling back to trimmed input.
            let candidate = draft == " " ? draft : trimmed
            if let ctrlSequence = TerminalCtrlModifier.controlSequence(for: candidate) {
                payload = ctrlSequence
                restoreDraft = nil
                commandInput = ""
            } else if trimmed.isEmpty {
                payload = "\r"
                restoreDraft = nil
                commandInput = ""
            } else {
                payload = trimmed
                restoreDraft = draft
                commandInput = ""
            }
        } else if trimmed.isEmpty {
            payload = "\r"
            restoreDraft = nil
            commandInput = ""
        } else {
            payload = trimmed
            restoreDraft = draft
            commandInput = ""
        }

        userInputSequence &+= 1
        await enqueueSessionOperation(
            sessionID: session.sessionID,
            kind: .input(payload: payload, restoreDraft: restoreDraft)
        )
    }

    /// Serializes rapid quick-key taps in a strict per-session FIFO queue instead of dropping taps while sending.
    public func sendQuickKey(_ key: TerminalQuickKey) async {
        guard let session = activeSession, session.status.isInteractive else { return }
        userInputSequence &+= 1
        await enqueueSessionOperation(
            sessionID: session.sessionID,
            kind: .input(payload: key.sequence, restoreDraft: nil)
        )
    }

    @discardableResult
    public func copyScrollback() -> String? {
        guard let session = activeSession, !session.outputLines.isEmpty else { return nil }
        let plain = session.outputLines
            .map { TerminalAnsiParser.plainText(for: $0.text) }
            .joined(separator: "\n")
        lastCopiedText = plain
        bannerMessage = "Copied \(session.outputLines.count) terminal line(s)."
        return plain
    }

    @discardableResult
    public func copyLine(_ line: TerminalOutputLine) -> String {
        let plain = TerminalAnsiParser.plainText(for: line.text)
        lastCopiedText = plain
        bannerMessage = "Copied terminal line."
        return plain
    }

    /// Serializes scrollback clears with input writes per session so a late clear never erases subsequent output
    /// and a stale input never resurrects cleared lines.
    public func clearScrollback() async {
        guard let session = activeSession else { return }
        await enqueueSessionOperation(sessionID: session.sessionID, kind: .clearScrollback)
    }

    public func reconnectActiveSession() async {
        guard let session = activeSession, !isReconnecting else { return }
        isReconnecting = true
        defer { isReconnecting = false }
        await enqueueSessionOperation(sessionID: session.sessionID, kind: .reconnect)
    }

    public func requestKillActiveSession() {
        pendingKillSessionID = activeSession?.sessionID
    }

    public func cancelKillSession() {
        pendingKillSessionID = nil
    }

    public func confirmKillSession() async {
        guard let targetID = pendingKillSessionID else { return }
        pendingKillSessionID = nil
        loadGeneration &+= 1
        let gen = loadGeneration
        bannerMessage = nil
        do {
            let next = try await client.closeTerminalSession(sessionID: targetID)
            guard gen == loadGeneration else { return }
            loadState = .loaded(Self.clampedSnapshot(next))
            bannerMessage = "Closed terminal session."
        } catch {
            guard gen == loadGeneration else { return }
            bannerMessage = error.localizedDescription
        }
    }

    private func enqueueSessionOperation(sessionID: String, kind: SessionOperationKind) async {
        if case .input = kind {
            activeInputOperations += 1
            isSendingInput = true
        }
        defer {
            if case .input = kind {
                activeInputOperations = max(0, activeInputOperations - 1)
                isSendingInput = activeInputOperations > 0
            }
        }

        if drainingSessionIDs.contains(sessionID) {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                pendingOperationsBySession[sessionID, default: []].append(
                    QueuedSessionOperation(kind: kind, continuation: continuation)
                )
            }
            return
        }

        drainingSessionIDs.insert(sessionID)
        defer {
            drainingSessionIDs.remove(sessionID)
            if pendingOperationsBySession[sessionID]?.isEmpty == true {
                pendingOperationsBySession.removeValue(forKey: sessionID)
            }
        }

        await executeSessionOperation(sessionID: sessionID, kind: kind)

        while var queue = pendingOperationsBySession[sessionID], !queue.isEmpty {
            let next = queue.removeFirst()
            pendingOperationsBySession[sessionID] = queue
            await executeSessionOperation(sessionID: sessionID, kind: next.kind)
            next.continuation.resume()
        }
    }

    private func executeSessionOperation(sessionID: String, kind: SessionOperationKind) async {
        guard sessions.contains(where: { $0.sessionID == sessionID }) else { return }
        switch kind {
        case .input(let payload, let restoreDraft):
            if activeSession?.sessionID == sessionID {
                bannerMessage = nil
            }
            do {
                let updated = try await client.sendTerminalInput(sessionID: sessionID, input: payload)
                replaceSession(updated)
            } catch {
                if let restoreDraft, activeSession?.sessionID == sessionID, commandInput.isEmpty {
                    commandInput = restoreDraft
                }
                if activeSession?.sessionID == sessionID {
                    bannerMessage = error.localizedDescription
                }
            }

        case .clearScrollback:
            if activeSession?.sessionID == sessionID {
                bannerMessage = nil
            }
            do {
                let updated = try await client.clearTerminalScrollback(sessionID: sessionID)
                replaceSession(updated)
                if activeSession?.sessionID == sessionID {
                    bannerMessage = "Cleared scrollback for \(updated.metadata.title)."
                }
            } catch {
                if activeSession?.sessionID == sessionID {
                    bannerMessage = error.localizedDescription
                }
            }

        case .reconnect:
            if activeSession?.sessionID == sessionID {
                bannerMessage = nil
            }
            do {
                let updated = try await client.reconnectTerminalSession(sessionID: sessionID)
                replaceSession(updated)
                if activeSession?.sessionID == sessionID {
                    bannerMessage = "Reconnected \(updated.metadata.title) (gen \(updated.reconnectGeneration))."
                }
            } catch {
                if activeSession?.sessionID == sessionID {
                    bannerMessage = error.localizedDescription
                }
            }
        }
    }

    private func replaceSession(_ updated: TerminalSessionItem) {
        guard case .loaded(let snap) = loadState else { return }
        guard snap.sessions.contains(where: { $0.sessionID == updated.sessionID }) else { return }
        let clamped = Self.clampedSession(updated)
        let replaced = snap.sessions.map { $0.sessionID == clamped.sessionID ? clamped : $0 }
        loadState = .loaded(
            TerminalSnapshot(
                revision: snap.revision + 1,
                activeSessionID: snap.activeSessionID ?? clamped.sessionID,
                resizeDebounceMs: snap.resizeDebounceMs,
                sessions: replaced
            )
        )
    }

    private static func clampedSnapshot(_ snap: TerminalSnapshot) -> TerminalSnapshot {
        TerminalSnapshot(
            revision: snap.revision,
            activeSessionID: snap.activeSessionID,
            resizeDebounceMs: snap.resizeDebounceMs,
            sessions: snap.sessions.map(clampedSession)
        )
    }

    private static func clampedSession(_ session: TerminalSessionItem) -> TerminalSessionItem {
        let cap = max(1, session.metadata.scrollbackLimit)
        guard session.outputLines.count > cap else { return session }
        let bounded = Array(session.outputLines.suffix(cap))
        return TerminalSessionItem(
            sessionID: session.sessionID,
            environmentID: session.environmentID,
            threadID: session.threadID,
            cwd: session.cwd,
            status: session.status,
            exitCode: session.exitCode,
            dimensions: session.dimensions,
            metadata: TerminalMetadata(
                title: session.metadata.title,
                scrollbackLines: bounded.count,
                scrollbackLimit: session.metadata.scrollbackLimit,
                altScreen: session.metadata.altScreen,
                bellCount: session.metadata.bellCount,
                lastOutputAtMs: session.metadata.lastOutputAtMs
            ),
            reconnectGeneration: session.reconnectGeneration,
            cursor: session.cursor,
            outputLines: bounded
        )
    }
}
