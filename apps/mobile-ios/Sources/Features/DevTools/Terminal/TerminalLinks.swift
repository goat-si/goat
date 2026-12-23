import Foundation

/// What a terminal link needs to know about its thread. The terminal runs on the thread's computer, so its localhost is there.
struct TerminalLinkContext: Equatable {
    var thread: GoatThreadRef?
    var projectID: String?
    var cwd: String?
    var machineName = ""
    /// The computer's own LAN or tailnet host, when this phone connects to it directly.
    var directHost: String?
}

/// Somewhere a terminal link can open, best first.
enum TerminalLinkDestination: Equatable {
    case pullRequest(GoatRoute, number: Int)
    case issue(ForgeIssueRef, cwd: String)
    /// A browser tab on the thread's computer, shown in the live view. It also reaches a server that listens on localhost only.
    case computerPage(URL)
    case web(URL)
    /// A localhost address of a computer this phone has no way to.
    case unreachable(address: String)
}

struct TerminalLinkAction {
    let title: String
    let symbol: String
    var isEnabled = true
    let perform: @MainActor () -> Void
}

enum TerminalLinks {
    /// `canOpen` says whether this build can draw a destination. Every web page can also open in the browser.
    static func destinations(
        for url: URL, context: TerminalLinkContext, canOpen: (TerminalLinkDestination) -> Bool
    ) -> [TerminalLinkDestination] {
        if isLoopback(url) {
            var found = [TerminalLinkDestination.computerPage(url)].filter(canOpen)
            if let direct = context.directHost.flatMap({ replacingHost(of: url, with: $0) }) { found.append(.web(direct)) }
            return found.isEmpty ? [.unreachable(address: address(of: url))] : found
        }
        return [pullRequest(url, context), issue(url, context)].compactMap { $0 }.filter(canOpen) + [.web(url)]
    }

    /// Host and port, as the terminal showed them.
    static func address(of url: URL) -> String {
        let host = url.host() ?? ""
        let shown = host.contains(":") ? "[\(host)]" : host
        return url.port.map { "\(shown):\($0)" } ?? shown
    }

    /// Addresses that mean "this computer" (packages/client-runtime/src/connection/environmentLoopbackUrl.ts).
    static func isLoopback(_ url: URL) -> Bool {
        guard var host = url.host()?.lowercased() else { return false }
        if host.hasSuffix(".") { host.removeLast() }
        if ["localhost", "0.0.0.0", "::1", "::"].contains(host) || host.hasSuffix(".localhost") { return true }
        if host.hasPrefix("::ffff:127.") || host.hasPrefix("::ffff:7f") { return true }
        return ipv4(host)?.first == 127
    }

    /// The host part of a direct address, when it is on a private network. A public address or a relay is no way to a server
    /// that only the computer's own network can see.
    static func privateHost(ofAddress address: String) -> String? {
        let host: String
        if address.hasPrefix("[") {
            host = String(address.dropFirst().prefix { $0 != "]" }).lowercased()
        } else if address.filter({ $0 == ":" }).count > 1 {
            host = address.lowercased()
        } else {
            host = String(address.prefix { $0 != ":" }).lowercased()
        }
        if let octets = ipv4(host) {
            let isPrivate = octets[0] == 10 || (octets[0] == 172 && (16...31).contains(octets[1]))
                || (octets[0] == 192 && octets[1] == 168) || (octets[0] == 100 && (64...127).contains(octets[1]))
                || (octets[0] == 169 && octets[1] == 254)
            return isPrivate ? host : nil
        }
        if host.contains(":") {
            guard let first = host.split(separator: ":").first, let value = UInt16(first, radix: 16) else { return nil }
            return value & 0xFE00 == 0xFC00 ? host : nil
        }
        return host.hasSuffix(".local") || host.hasSuffix(".ts.net") ? host : nil
    }

    private static func ipv4(_ host: String) -> [UInt8]? {
        let octets = host.split(separator: ".", omittingEmptySubsequences: false).compactMap { UInt8($0) }
        return octets.count == 4 && host.filter({ $0 == "." }).count == 3 ? octets : nil
    }

    private static func replacingHost(of url: URL, with host: String) -> URL? {
        var components = URLComponents(url: url, resolvingAgainstBaseURL: false)
        components?.encodedHost = host.contains(":") ? "[\(host)]" : host
        return components?.url
    }

    private static func pullRequest(_ url: URL, _ context: TerminalLinkContext) -> TerminalLinkDestination? {
        guard let thread = context.thread, let projectID = context.projectID, !projectID.isEmpty,
              let route = PullRequestLinkParser.route(
                  fromURL: url.absoluteString, environmentId: thread.environmentId, projectId: projectID, threadId: thread.threadId
              ),
              case .pullRequest(_, _, _, let number, _, _, _) = route else { return nil }
        return .pullRequest(route, number: number)
    }

    /// GitHub and Forgejo /<owner>/<repo>/issues/<n>, GitLab /<group...>/<repo>/-/issues/<n>.
    private static func issue(_ url: URL, _ context: TerminalLinkContext) -> TerminalLinkDestination? {
        guard context.thread != nil, let cwd = context.cwd, !cwd.isEmpty, let host = url.host() else { return nil }
        let parts = url.pathComponents.filter { $0 != "/" }
        guard let at = parts.firstIndex(of: "issues"), at >= 2, parts.count > at + 1,
              let number = Int(parts[at + 1]), number > 0 else { return nil }
        let repository = parts[at - 1] == "-" ? parts[..<(at - 1)] : parts[..<at]
        guard repository.count == 2 || (repository.count > 2 && parts[at - 1] == "-") else { return nil }
        return .issue(ForgeIssueRef(host: host, repository: repository.joined(separator: "/"), number: number), cwd: cwd)
    }
}

extension TerminalViewModel {
    /// Looked up when a link is tapped, so opening a terminal costs nothing extra.
    func linkContext() async -> TerminalLinkContext {
        var context = TerminalLinkContext(cwd: threadWorktreePath ?? activeSession?.worktreePath ?? activeSession?.cwd)
        guard let environmentID, let threadID else { return context }
        context.thread = GoatThreadRef(environmentId: environmentID, threadId: threadID)
        guard let snapshot = try? await client.loadWorkspaceSnapshot() else { return context }
        let raw = HostScopedThreadID.rawThreadID(from: threadID)
        let thread = snapshot.threads.first {
            $0.machineID == environmentID && HostScopedThreadID.rawThreadID(from: $0.id) == raw
        }
        context.projectID = thread?.projectID
        let machine = snapshot.machines.first { $0.id == environmentID }
        context.machineName = thread?.machineName ?? machine?.name ?? ""
        // Another computer runs a thread behind this one, and the phone's direct address is not that computer's.
        if let machine, machine.routeKind != .penRelay, !LiveSurfaceThreadIds.isRemoteMachineThread(threadID) {
            context.directHost = TerminalLinks.privateHost(ofAddress: machine.hostAddress)
        }
        return context
    }
}
