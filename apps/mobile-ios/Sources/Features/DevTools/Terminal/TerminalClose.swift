import SwiftUI

extension TerminalSessionItem {
    /// Closing ends whatever the terminal still runs, so a live one asks first. A program that failed inside a live shell does not
    /// end the shell.
    public var asksBeforeClose: Bool {
        switch status {
        case .running, .starting, .reconnecting: true
        case .exited, .error, .closed: false
        }
    }
}

extension TerminalViewModel {
    /// The terminals of the same thread on the same computer. A screen opened without a thread lists those of every computer.
    func siblings(of id: String) -> [TerminalSessionItem] {
        guard let session = sessions.first(where: { $0.sessionID == id }) else { return sessions }
        let thread = HostScopedThreadID.rawThreadID(from: session.threadID)
        return sessions.filter {
            $0.environmentID == session.environmentID && HostScopedThreadID.rawThreadID(from: $0.threadID) == thread
        }
    }

    public var canClose: Bool { access.canOperate && activeSession != nil && !isClosing }
}
