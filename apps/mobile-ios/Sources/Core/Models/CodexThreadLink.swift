import Foundation

/// The Codex app's own link to a conversation, `codex://threads/<uuid>` (#7315). An import makes the thread `codex-<uuid>` of it, so
/// the link names that thread. Its other addresses mean nothing here.
enum CodexThreadLink {
    static let prefix = "codex://threads/"
    private static let threadPrefix = "codex-"

    static func threadID(ofLink href: String) -> String? {
        guard href.count > prefix.count, href.prefix(prefix.count).lowercased() == prefix else { return nil }
        return session(String(href.dropFirst(prefix.count))).map { threadPrefix + $0 }
    }

    /// The session behind the id of an imported thread. A thread GOAT itself started on that session has another id.
    static func sessionID(ofThreadID threadID: String) -> String? {
        threadID.hasPrefix(threadPrefix) ? session(String(threadID.dropFirst(threadPrefix.count))) : nil
    }

    /// The session a card's `engineRef` names, when Codex runs the thread.
    static func sessionID(ofEngine engineRef: [String: Any]?) -> String? {
        guard engineRef?["driver"] as? String == "codex" else { return nil }
        return (engineRef?["id"] as? String).flatMap(session)
    }

    private static func session(_ text: String) -> String? {
        let groups = text.utf8.split(separator: UInt8(ascii: "-"), omittingEmptySubsequences: false)
        guard groups.map(\.count) == [8, 4, 4, 4, 12] else { return nil }
        let isHex = groups.allSatisfy { $0.allSatisfy { (48...57).contains($0) || (65...70).contains($0) || (97...102).contains($0) } }
        return isHex ? text.lowercased() : nil
    }
}
