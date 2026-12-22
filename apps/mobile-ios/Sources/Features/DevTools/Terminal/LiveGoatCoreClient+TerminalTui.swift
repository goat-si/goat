import Foundation

/// EN/KO localization for opening a thread TUI terminal (`terminal_open_tui`, `U-P1-4`).
public enum TerminalTuiL10n {
    private static func pick(_ en: String, ko: String, locale: Locale) -> String {
        GoatL10n.isKoreanLocale(locale) ? ko : en
    }

    public static func openTuiTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Open TUI", ko: "TUI 열기", locale: locale)
    }

    public static func openTuiSubtitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Launch the interactive CLI session for this thread", ko: "이 스레드의 대화형 CLI 세션을 열어요", locale: locale)
    }

    public static func openTuiFailed(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Could not open TUI terminal.", ko: "TUI 터미널을 열 수 없었어요.", locale: locale)
    }
}

/// Phone-allowed `terminal_open_tui` RPC seam (`phone_policy.rs:416`).
public protocol GoatTerminalTuiClientProtocol: Sendable {
    func openTerminalTui(
        environmentID: String?,
        threadID: String,
        cols: Int,
        rows: Int
    ) async throws -> TerminalSnapshot
}

public extension GoatTerminalTuiClientProtocol {
    func openTerminalTui(
        environmentID: String? = nil,
        threadID: String,
        cols: Int = 120,
        rows: Int = 30
    ) async throws -> TerminalSnapshot {
        try await openTerminalTui(environmentID: environmentID, threadID: threadID, cols: cols, rows: rows)
    }
}

extension LiveGoatCoreClient: GoatTerminalTuiClientProtocol {
    public func openTerminalTui(
        environmentID: String? = nil,
        threadID: String,
        cols: Int = 120,
        rows: Int = 30
    ) async throws -> TerminalSnapshot {
        let trimmedThread = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedThread.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "terminal_open_tui requires a non-empty threadId.")
        }
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: environmentID?.isEmpty == false ? environmentID : nil,
            scopedOrRawThreadID: trimmedThread
        )
        let wireThreadID = target.wireThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !wireThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "terminal_open_tui requires a valid threadId.")
        }
        let clampedCols = max(1, min(1000, cols))
        let clampedRows = max(1, min(500, rows))
        var payload: [String: Any] = [
            "threadId": wireThreadID,
            "cols": clampedCols,
            "rows": clampedRows,
        ]
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "terminal_open_tui",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        guard let termObj = root["terminal"] as? [String: Any],
              let returnedTerminalID = (termObj["terminalId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !returnedTerminalID.isEmpty,
              let stored = projectStoredTerminalSession(
                  termObj,
                  target: target,
                  fallbackID: returnedTerminalID,
                  fallbackCwd: termObj["cwd"] as? String,
                  fallbackWorktreePath: termObj["worktreePath"] as? String,
                  fallbackTitle: (termObj["title"] as? String) ?? "TUI"
              ) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a terminal summary for terminal_open_tui.")
        }
        frames.botSettings.terminalSessions.upsert(stored)
        rememberTerminalSessions([stored.item])
        notifyTerminalsChanged()
        let sessions = frames.botSettings.terminalSessions.allEntries()
            .filter {
                $0.transportEnvironmentID == target.transportEnvironmentID
                    && $0.remoteMachine?.nodeID == target.remoteMachine?.nodeID
                    && $0.wireThreadID == target.wireThreadID
            }
            .map(\.item)
        return TerminalSnapshot(
            revision: 1,
            activeSessionID: stored.item.sessionID,
            sessions: sessions.isEmpty ? [stored.item] : sessions
        )
    }
}

extension CutoverGatedGoatCoreClient: GoatTerminalTuiClientProtocol {
    public func openTerminalTui(
        environmentID: String?,
        threadID: String,
        cols: Int,
        rows: Int
    ) async throws -> TerminalSnapshot {
        try await gated("opening TUI terminal") { underlying in
            guard let tuiClient = underlying as? any GoatTerminalTuiClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "openTerminalTui")
            }
            return try await tuiClient.openTerminalTui(
                environmentID: environmentID,
                threadID: threadID,
                cols: cols,
                rows: rows
            )
        }
    }
}

extension DeferredLiveGoatCoreClient: GoatTerminalTuiClientProtocol {
    public func openTerminalTui(
        environmentID: String?,
        threadID: String,
        cols: Int,
        rows: Int
    ) async throws -> TerminalSnapshot {
        guard let tuiClient = resolveForPenPairing() as? any GoatTerminalTuiClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "openTerminalTui")
        }
        return try await tuiClient.openTerminalTui(
            environmentID: environmentID,
            threadID: threadID,
            cols: cols,
            rows: rows
        )
    }
}
