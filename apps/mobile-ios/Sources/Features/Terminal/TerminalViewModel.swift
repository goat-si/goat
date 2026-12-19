import Foundation
import Observation

@Observable
@MainActor
public final class TerminalViewModel {
    public let threadID: String?
    public let client: any GoatCoreClientProtocol

    public var commandInput: String = ""
    public var pendingKillSessionID: String?
    public private(set) var loadState: TerminalLoadState = .idle
    public private(set) var isSendingInput: Bool = false
    public private(set) var isReconnecting: Bool = false
    public private(set) var bannerMessage: String?

    private var loadGeneration: UInt64 = 0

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
        bannerMessage = nil
        do {
            let next = try await client.selectTerminalSession(sessionID: sessionID)
            loadState = .loaded(Self.clampedSnapshot(next))
        } catch {
            bannerMessage = error.localizedDescription
        }
    }

    public func createSession(cwd: String? = nil, title: String? = nil) async {
        bannerMessage = nil
        do {
            _ = try await client.createTerminalSession(threadID: threadID, cwd: cwd, title: title)
            let next = try await client.loadTerminalSnapshot(threadID: threadID)
            loadState = .loaded(Self.clampedSnapshot(next))
        } catch {
            bannerMessage = error.localizedDescription
        }
    }

    public func submitCommand() async {
        let trimmed = commandInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let session = activeSession, !isSendingInput else { return }
        let draft = commandInput
        commandInput = ""
        isSendingInput = true
        bannerMessage = nil
        defer { isSendingInput = false }
        do {
            let updated = try await client.sendTerminalInput(sessionID: session.sessionID, input: trimmed)
            replaceSession(updated)
        } catch {
            if commandInput.isEmpty {
                commandInput = draft
            }
            bannerMessage = error.localizedDescription
        }
    }

    public func sendQuickKey(_ key: TerminalQuickKey) async {
        guard let session = activeSession, !isSendingInput else { return }
        isSendingInput = true
        bannerMessage = nil
        defer { isSendingInput = false }
        do {
            let updated = try await client.sendTerminalInput(sessionID: session.sessionID, input: key.sequence)
            replaceSession(updated)
        } catch {
            bannerMessage = error.localizedDescription
        }
    }

    public func clearScrollback() async {
        guard let session = activeSession else { return }
        bannerMessage = nil
        do {
            let updated = try await client.clearTerminalScrollback(sessionID: session.sessionID)
            replaceSession(updated)
            bannerMessage = "Cleared scrollback for \(updated.metadata.title)."
        } catch {
            bannerMessage = error.localizedDescription
        }
    }

    public func reconnectActiveSession() async {
        guard let session = activeSession, !isReconnecting else { return }
        isReconnecting = true
        bannerMessage = nil
        defer { isReconnecting = false }
        do {
            let updated = try await client.reconnectTerminalSession(sessionID: session.sessionID)
            replaceSession(updated)
            bannerMessage = "Reconnected \(updated.metadata.title) (gen \(updated.reconnectGeneration))."
        } catch {
            bannerMessage = error.localizedDescription
        }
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
        bannerMessage = nil
        do {
            let next = try await client.closeTerminalSession(sessionID: targetID)
            loadState = .loaded(Self.clampedSnapshot(next))
            bannerMessage = "Closed terminal session."
        } catch {
            bannerMessage = error.localizedDescription
        }
    }

    private func replaceSession(_ updated: TerminalSessionItem) {
        guard case .loaded(let snap) = loadState else { return }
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
