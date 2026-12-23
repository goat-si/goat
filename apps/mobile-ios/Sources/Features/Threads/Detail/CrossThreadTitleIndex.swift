import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Titles of threads that the loaded feed itself names: threads it started, and reports that came back. A card for a thread of
/// another machine finds its title here without asking that machine.
///
/// The shared core's `FeedThreadTitleIndex` holds the names by machine and thread id. Swift only says which machine is this one,
/// because the core does not know the computer the feed was opened on.
struct CrossThreadTitleIndex: Sendable {
    static let empty = CrossThreadTitleIndex(entries: [])

    private struct Name {
        let threadID: String
        let title: String?
        let host, nodeID: String?
        let isPlaced: Bool
    }
    private struct Place { var host, nodeID: String? }
    /// Stands for the feed's own machine, however a row names it.
    private static let here = Place(host: "\u{1}here", nodeID: "\u{1}here")

    /// The name of a machine only its id is known of.
    private static let unnamed = "\u{1}unnamed"

    private let handle: FeedThreadTitleIndexHandle
    /// The thread around the feed, which says what "here" is.
    private let context: TurnThreadCardsContext
    /// Ids the names carry. A caller's label can be an id or a name.
    private let nodeIDs: Set<String>

    init(entries: [ThreadFeedSourceEntry], context: TurnThreadCardsContext = TurnThreadCardsContext()) {
        self.init(names: entries.flatMap { entry -> [Name] in
            switch entry {
            case .activity(let activity):
                return activity.turnThreadCards.map {
                    Name(threadID: $0.threadID, title: $0.title, host: $0.hostLabel, nodeID: $0.nodeID, isPlaced: $0.placed)
                }
            case .message(let message):
                return message.item.childReport.map {
                    [Name(threadID: $0.childThreadID, title: $0.title, host: nil, nodeID: nil, isPlaced: false)]
                } ?? []
            case .item:
                return []
            }
        }, context: context)
    }

    private init(names: [Name], context: TurnThreadCardsContext) {
        let nodeIDs = Set(names.compactMap { CrossThreadText.trimmed($0.nodeID) })
        self.nodeIDs = nodeIDs
        self.context = context
        handle = FeedThreadTitleIndexHandle(entries: names.compactMap { name in
            guard CrossThreadText.trimmed(name.title) != nil else { return nil }
            let place = Self.place(
                threadID: name.threadID, host: name.host, nodeID: name.nodeID, isPlaced: name.isPlaced, nodeIDs: nodeIDs, context: context
            )
            return .name(name: FfiFeedThreadName(
                threadId: ComposerRemoteThreadIDParser.parse(name.threadID).rawThreadID, title: name.title,
                host: place.host, nodeId: place.nodeID
            ))
        })
    }

    /// The latest title of the card's thread on the card's machine.
    func title(for card: ThreadFeedTurnThreadCard) -> String? {
        title(of: card.threadID, at: place(threadID: card.threadID, host: card.hostLabel, nodeID: card.nodeID, isPlaced: card.placed))
    }

    /// `machines` are ids or names of one machine, as a message gives them. The host also writes "name (id)".
    func title(of threadID: String, machines: [String] = []) -> String? {
        let labels = machines.compactMap(CrossThreadText.trimmed)
        guard !labels.isEmpty else { return title(of: threadID, at: place(threadID: threadID, host: nil, nodeID: nil, isPlaced: false)) }
        return labels.lazy.compactMap { label in
            guard label.hasSuffix(")"), let open = label.lastIndex(of: "(") else {
                return title(of: threadID, at: place(threadID: threadID, host: label, nodeID: nil, isPlaced: false))
            }
            let id = String(label[label.index(after: open)...].dropLast())
            return title(of: threadID, at: place(threadID: threadID, host: String(label[..<open]), nodeID: id, isPlaced: false))
        }.first
    }

    /// The title the thread list gives the card's thread on the card's machine. Nil when the list leaves open which thread is meant.
    static func listedTitle(
        for card: ThreadFeedTurnThreadCard, in threads: [ThreadSummary], context: TurnThreadCardsContext
    ) -> String? {
        let raw = ComposerRemoteThreadIDParser.parse(card.threadID).rawThreadID
        var titles: [String: String] = [:]
        var names: [Name] = []
        for thread in threads {
            // Drawn with every reply and the list can be long, so most ids are left out before they are read.
            guard thread.id.hasSuffix(raw) else { continue }
            let id = ComposerRemoteThreadIDParser.parse(thread.id)
            guard id.rawThreadID == raw, let title = CrossThreadText.trimmed(thread.title) else { continue }
            let environmentID = id.scopedEnvironmentID ?? thread.machineID
            let host = CrossThreadText.trimmed(thread.machineName)
            // Cards name a machine by its Pen node, the list by its environment. Only this machine is known by both.
            let isHere = id.remoteNodeID == nil && !environmentID.isEmpty && environmentID == context.environmentID
            let node = id.remoteNodeID ?? (isHere || host == nil ? environmentID : nil)
            let key = host?.lowercased() ?? node ?? ""
            // Two computers can share a name. Then nothing says whose title is right.
            guard titles.updateValue(title, forKey: key).map({ $0 == title }) != false else { return nil }
            names.append(Name(threadID: raw, title: title, host: host, nodeID: node, isPlaced: false))
        }
        return names.isEmpty ? nil : CrossThreadTitleIndex(names: names, context: context).title(for: card)
    }

    private func title(of threadID: String, at place: Place) -> String? {
        handle.titleOf(threadId: ComposerRemoteThreadIDParser.parse(threadID).rawThreadID, host: place.host, nodeId: place.nodeID)
    }

    private func place(threadID: String, host: String?, nodeID: String?, isPlaced: Bool) -> Place {
        Self.place(threadID: threadID, host: host, nodeID: nodeID, isPlaced: isPlaced, nodeIDs: nodeIDs, context: context)
    }

    /// A placed thread without a machine is here. The id of a thread can carry its machine too.
    private static func place(
        threadID: String, host: String?, nodeID: String?, isPlaced: Bool, nodeIDs: Set<String>, context: TurnThreadCardsContext
    ) -> Place {
        var place = Place(
            host: CrossThreadText.trimmed(host),
            nodeID: CrossThreadText.trimmed(nodeID) ?? ComposerRemoteThreadIDParser.parse(threadID).remoteNodeID
        )
        if place.nodeID == nil, let label = place.host, nodeIDs.contains(label) { place = Place(host: nil, nodeID: label) }
        guard place.host != nil || place.nodeID != nil || isPlaced else { return place }
        let card = ThreadFeedTurnThreadCard(threadID: threadID, childKind: .subthread, hostLabel: place.host, nodeID: place.nodeID)
        if card.machine(in: context) == .here { return here }
        // An id-only and a name-only mention cannot be told apart, and the core would match them. No title is better than a wrong one.
        if place.host == nil { place.host = unnamed }
        return place
    }
}
