import Foundation

/// Which socket the state of a machine belongs to: what it said in its hello, and what followed from that. While one socket takes over
/// from another, two of them can write it. The stores keep it by machine, so the end of the old socket would take what the new one brought.
///
/// Lock order: this lock -> the locks of the stores and of the client. Nothing may call in here while it holds one of those.
final class LiveConnectionOwners: @unchecked Sendable {
    /// A cleanup can end a request whose caller comes back here on the same thread.
    private let lock = NSRecursiveLock()
    private var socketIDByEnv: [String: String] = [:]

    /// From here on the state is this socket's. Call it before anything of the socket is stored: it waits for a cleanup that is running.
    func claim(environmentID: String, socketID: String) {
        guard !socketID.isEmpty else { return }
        lock.withLock { socketIDByEnv[environmentID] = socketID }
    }

    /// Runs `cleanUp` unless a later socket has the state. Without a socket it always runs. Returns whether it ran.
    @discardableResult
    func release(environmentID: String, socketID: String?, _ cleanUp: () -> Void) -> Bool {
        lock.withLock {
            if let socketID, !socketID.isEmpty, let owner = socketIDByEnv[environmentID], owner != socketID { return false }
            socketIDByEnv.removeValue(forKey: environmentID)
            cleanUp()
            return true
        }
    }
}
