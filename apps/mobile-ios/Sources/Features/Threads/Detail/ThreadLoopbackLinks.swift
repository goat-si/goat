import Foundation

/// `http://localhost:3000` in a thread is a server on the thread's computer. The phone reaches it at the computer's own address
/// (`resolveEnvironmentLoopbackUrl`, packages/client-runtime/src/connection/environmentLoopbackUrl.ts).
enum ThreadLoopbackLink {
    static func isLoopback(_ url: URL) -> Bool {
        guard ["http", "https"].contains(url.scheme?.lowercased() ?? ""), let raw = url.host?.lowercased() else { return false }
        let host = raw.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        return host == "localhost" || host.hasSuffix(".localhost") || ["0.0.0.0", "::", "::1"].contains(host)
            || host.range(of: #"^(?:::ffff:)?127(?:\.\d{1,3}){3}$"#, options: .regularExpression) != nil
    }

    /// The link at the first of the computer's direct addresses, with its own port and path.
    static func url(_ url: URL, onDirect endpoints: [String]) -> URL? {
        guard isLoopback(url), var parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return nil }
        for endpoint in endpoints {
            let address = endpoint.contains("://") ? endpoint : "tcp://" + endpoint
            guard let host = URLComponents(string: address)?.host, !host.isEmpty else { continue }
            parts.host = host
            if let moved = parts.url, !isLoopback(moved) { return moved }
        }
        return nil
    }
}

extension LiveGoatCoreClient {
    /// The direct addresses of the computer that runs the thread. A computer behind a hub has none that the phone knows.
    func directEndpoints(threadID: String, machineID: String?) -> [String] {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID), target.remoteMachineNodeID == nil else { return [] }
        return lock.withLock { pairedMachines[target.transportEnvironmentID]?.direct } ?? []
    }
}
