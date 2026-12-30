import Foundation

/// Splits a thread id as this phone keeps it (`<env>::<id>`, `goat2-remote:<node>:<id>`) into the thread's own id and its machine.
public enum ComposerRemoteThreadIDParser {
    public struct Parsed: Sendable, Equatable, Hashable {
        public let scopedEnvironmentID: String?
        public let remoteNodeID: String?
        public let rawThreadID: String

        public var logicalEnvironmentID: String? { remoteNodeID ?? scopedEnvironmentID }
    }

    public static func parse(_ value: String) -> Parsed {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines), scoped = HostScopedThreadID.parse(trimmed)
        let inner = (scoped?.threadID ?? trimmed).trimmingCharacters(in: .whitespacesAndNewlines)
        let remote = MobileWireRoutingBridge.parseRemoteThreadID(inner)
        return Parsed(
            scopedEnvironmentID: scoped?.environmentID.trimmedNonEmpty, remoteNodeID: remote?.nodeID, rawThreadID: remote?.rawThreadID ?? inner
        )
    }
}

/// Thread-mention metadata registry preserving origin machine (`nodeId`/`name`) for remote `@thread:` picks.
public final class ComposerThreadMentionRegistry: @unchecked Sendable {
    public static let shared = ComposerThreadMentionRegistry()
    private static let maxEntries = 256

    public struct Entry: Sendable, Equatable {
        public let rawThreadID: String
        public let title: String
        public let machineID: String?
        public let machineName: String?
        /// The bot whose chat the thread is, once it was offered as one.
        public var bot: CrossThreadBot?
    }

    private let lock = NSLock()
    private var byRawID: [String: Entry] = [:]
    private var order: [String] = []

    public init() {}

    public func register(rawThreadID: String, title: String, machineID: String?, machineName: String?) {
        let parsed = ComposerRemoteThreadIDParser.parse(rawThreadID)
        let key = parsed.rawThreadID
        guard !key.isEmpty else { return }
        let resolvedMachineID = parsed.remoteNodeID ?? machineID?.trimmingCharacters(in: .whitespacesAndNewlines)
        lock.withLock {
            byRawID[key] = Entry(
                rawThreadID: key, title: title,
                machineID: resolvedMachineID?.isEmpty == false ? resolvedMachineID : nil,
                machineName: machineName?.trimmingCharacters(in: .whitespacesAndNewlines),
                bot: byRawID[key]?.bot
            )
            order.removeAll { $0 == key }
            order.append(key)
            while order.count > Self.maxEntries {
                byRawID.removeValue(forKey: order.removeFirst())
            }
        }
    }

    /// Offers `bot` as a mention of its chat, so that the sent record names the bot.
    func register(bot: CrossThreadBot, rawThreadID: String) {
        register(rawThreadID: rawThreadID, title: bot.name, machineID: bot.machineID, machineName: nil)
        lock.withLock { byRawID[ComposerRemoteThreadIDParser.parse(rawThreadID).rawThreadID]?.bot = bot }
    }

    public func lookup(rawThreadID: String) -> Entry? {
        let key = ComposerRemoteThreadIDParser.parse(rawThreadID).rawThreadID
        return lock.withLock { byRawID[key] }
    }
}
