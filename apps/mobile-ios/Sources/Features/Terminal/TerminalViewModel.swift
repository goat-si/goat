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
            loadState = .loaded(next)
        } catch {
            guard gen == loadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func selectSession(_ sessionID: String) async {
        bannerMessage = nil
        do {
            let next = try await client.selectTerminalSession(sessionID: sessionID)
            loadState = .loaded(next)
        } catch {
            bannerMessage = error.localizedDescription
        }
    }

    public func createSession(cwd: String? = nil, title: String? = nil) async {
        bannerMessage = nil
        do {
            _ = try await client.createTerminalSession(threadID: threadID, cwd: cwd, title: title)
            let next = try await client.loadTerminalSnapshot(threadID: threadID)
            loadState = .loaded(next)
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
            loadState = .loaded(next)
            bannerMessage = "Closed terminal session."
        } catch {
            bannerMessage = error.localizedDescription
        }
    }

    private func replaceSession(_ updated: TerminalSessionItem) {
        guard case .loaded(let snap) = loadState else { return }
        let replaced = snap.sessions.map { $0.sessionID == updated.sessionID ? updated : $0 }
        loadState = .loaded(
            TerminalSnapshot(
                revision: snap.revision + 1,
                activeSessionID: snap.activeSessionID ?? updated.sessionID,
                resizeDebounceMs: snap.resizeDebounceMs,
                sessions: replaced
            )
        )
    }
}
