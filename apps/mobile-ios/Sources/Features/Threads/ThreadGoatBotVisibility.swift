import Foundation

/// The GOAT Bot threads RN's lists leave out by id: GOAT Bot conversations (session, main and member bot threads) and
/// every task's worker (`goatBotSessionThread.ts:1-25`, `visibility.ts:51-55,75-88,196-205`). RN also leaves out what a
/// bot dispatched by the thread's own record (`botSession`, `botWorkKind`, `launchedBy`) and the children below
/// them; `ThreadSummary` has none of those fields yet (missing client fields), so only the id rule applies.
public enum ThreadGoatBotVisibility {
    static let prefixes = [
        "goat-bot-session:", "channel-bot:", "channel-member-bot:", "channel-worker:", "remote-channel-worker:",
    ]

    public static func isGoatBotThread(id: String) -> Bool {
        let raw = rawThreadID(id)
        return prefixes.contains { raw.hasPrefix($0) }
    }

    /// The host's own thread id: the live client scopes ids to their host as `<environment>::<raw id>`.
    static func rawThreadID(_ id: String) -> String {
        guard let range = id.range(of: "::") else { return id }
        return String(id[range.upperBound...])
    }
}
