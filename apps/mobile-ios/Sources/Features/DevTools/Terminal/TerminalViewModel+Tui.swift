import Foundation

/// TUI launch extension (`terminal_open_tui`, `U-P1-4`) on `TerminalViewModel`.
extension TerminalViewModel {
    /// True when the terminal screen can launch a thread TUI session via `terminal_open_tui`.
    public var canOpenTui: Bool {
        guard access.canOperate,
              let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return false
        }
        return client is any GoatTerminalTuiClientProtocol
    }

    /// Opens or attaches the thread's interactive TUI session (`terminal_open_tui`) and switches to it.
    @discardableResult
    public func openTuiSession(cols: Int = 120, rows: Int = 30) async -> Bool {
        guard !isOpeningTui,
              access.canOperate,
              let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let tuiClient = client as? any GoatTerminalTuiClientProtocol else {
            return false
        }
        isOpeningTui = true
        defer { isOpeningTui = false }
        do {
            let next = try await tuiClient.openTerminalTui(
                environmentID: environmentID,
                threadID: threadID,
                cols: cols,
                rows: rows
            )
            applyOpenedTuiSnapshot(next)
            return true
        } catch {
            let message = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            showOutputError(message.isEmpty ? TerminalTuiL10n.openTuiFailed() : message)
            return false
        }
    }
}
