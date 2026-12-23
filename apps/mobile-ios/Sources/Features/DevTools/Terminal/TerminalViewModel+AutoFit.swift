import Foundation

/// A grid this phone measured and has not sent yet.
struct TerminalPendingFit: Equatable {
    let sessionID: String
    let grid: TerminalDimensions
}

/// Sizes the shared terminal to this phone (RN reportGridSize, ThreadTerminalRouteScreen.tsx:588; Android resizeActiveSession).
/// Only a new measurement here sends a size. When another device resizes the terminal later, the Tap to fit button offers to
/// take it back, so two open devices never fight over it.
extension TerminalViewModel {
    /// The terminal can take a size now. A change to true sends a grid measured before that.
    var canSendFit: Bool {
        access.canOperate && !isReconnecting && activeSession?.status.isInteractive == true
    }

    var showsFitButton: Bool {
        guard access.canOperate, pendingFit == nil, let localGrid, let session = activeSession else { return false }
        return session.dimensions != localGrid
    }

    /// The surface of a terminal measured how many cells fit on this phone. A surface that is only drawn again (a cleared
    /// scrollback, Light and Dark) reports the size it had, and that sends nothing (RN reportGridSize, terminal.ts).
    func measuredGrid(_ grid: TerminalDimensions, forSessionID id: String) {
        guard activeSession?.sessionID == id, grid.cols > 0, grid.rows > 0,
              measuredSessionID != id || localGrid != grid else { return }
        measuredSessionID = id
        localGrid = grid
        pendingFit = TerminalPendingFit(sessionID: id, grid: grid)
        scheduleFit()
    }

    /// Waits until the size settles (a rotation or the keyboard passes through several), then sends the last one.
    func scheduleFit() {
        fitTask?.cancel()
        guard pendingFit != nil else { return }
        let delay = snapshot?.resizeDebounceMs ?? 150
        fitTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(delay))
            guard !Task.isCancelled else { return }
            await self?.sendPendingFit()
        }
    }

    private func sendPendingFit() async {
        guard let fit = pendingFit, let session = activeSession else { return }
        guard session.sessionID == fit.sessionID else {
            pendingFit = nil
            return
        }
        guard canSendFit else { return }
        pendingFit = nil
        guard session.dimensions != fit.grid else { return }
        await fitTerminal(cols: fit.grid.cols, rows: fit.grid.rows)
    }
}
