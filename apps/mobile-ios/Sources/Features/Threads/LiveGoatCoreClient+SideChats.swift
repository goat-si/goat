import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The side chat opened last for each main thread, while the app runs. After a restart the cards decide.
final class LastSideChats: @unchecked Sendable {
    /// A card that is not here by then is not on the way any more.
    static let cardWait: TimeInterval = 30
    private let lock = NSLock()
    private var entries: [String: (thread: ThreadSummary, openedAt: Date)] = [:]

    func opened(_ thread: ThreadSummary, of parent: String) { lock.withLock { entries[parent] = (thread, Date()) } }

    func last(of parent: String) -> (thread: ThreadSummary, awaitsCard: Bool)? {
        lock.withLock { entries[parent].map { ($0.thread, Date().timeIntervalSince($0.openedAt) < Self.cardWait) } }
    }
}

/// Cards of an answer, collected where the frames arrive.
private final class ReadCards: @unchecked Sendable {
    private let lock = NSLock()
    private var cards: [[String: Any]] = []
    func add(_ card: [String: Any]) { lock.withLock { cards.append(card) } }
    var all: [[String: Any]] { lock.withLock { cards } }
}

extension LiveGoatCoreClient {
    /// The side chat "Open side chat" goes back to, or nil when the thread has none. The rule is the core's `resume_side_chat`.
    /// Throws when the phone cannot know, so that nobody gets a new side chat in place of the one they left.
    public func resumableSideChat(threadID: String) async throws -> ThreadSummary? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let parent = target.cacheScopedID, host = target.transportEnvironmentID
        let machine = HostScopedThreadID.environmentID(from: parent) ?? target.logicalEnvironmentID
        let last = lastSideChats.last(of: parent)
        let socketID = lock.withLock { socketIDByEnv[host] } ?? ""
        // Until the first answer of a connection is complete, a card on the phone can be of a side chat that was archived meanwhile.
        let isCatchingUp = !socketID.isEmpty && self.isCatchingUp(environmentID: host)
        var threads = isCatchingUp ? [:] : heldSideChats(of: target.wireThreadID, on: machine)
        if let last, let card = threads[Self.ownID(last.thread.id)], !card.isArchived { return card }
        guard !socketID.isEmpty else { throw GoatCoreError.environmentOffline(environmentID: host) }
        let sendsOnlyActive = frames.fleetPages.supportsZeroIdle(for: host)
        let tooEarly = GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The host didn't answer. Try again in a moment."))
        guard frames.fleetPages.hasHello(from: socketID, environmentID: host), sendsOnlyActive || !isCatchingUp else { throw tooEarly }
        var hadCard = last?.awaitsCard == false
        if sendsOnlyActive {
            if let read = try await readSideChats(of: target) {
                threads.merge(read) { $1 }
                hadCard = true
            } else {
                // The cards are all there is, and they lack the idle side chats. So a missing one says nothing about the last one.
                guard !isCatchingUp else { throw tooEarly }
                hadCard = false
            }
        }
        let id = resumeSideChat(
            parentId: target.wireThreadID, machine: machine,
            cards: threads.map { id, thread in
                FfiSideChatCard(
                    id: id, machine: machine, sideChatOf: target.wireThreadID, isArchived: thread.isArchived, hasConversation: Self.hasConversation(thread),
                    createdMs: thread.createdAt.map { Int64($0.timeIntervalSince1970 * 1000) }
                )
            },
            last: last.map { FfiLastSideChat(id: Self.ownID($0.thread.id), hadCard: hadCard) }
        )
        guard let id, let found = threads[id] ?? last?.thread else { return nil }
        lastSideChats.opened(found, of: parent)
        return found
    }

    private func heldSideChats(of parentID: String, on machine: String) -> [String: ThreadSummary] {
        frames.liveThreads().reduce(into: [:]) { held, thread in
            guard thread.sideChatOfThreadID.map(Self.ownID) == parentID,
                  (frames.catalog.transportEnvironmentID(forLocalNodeID: thread.machineID) ?? thread.machineID) == machine else { return }
            held[Self.ownID(thread.id)] = thread
        }
    }

    /// Reads the threads under the main thread on its machine. A host that sends only active cards first leaves idle side chats
    /// out. Their cards join the thread cards, so the side chat has its header, and the host keeps them up to date. Nil when the
    /// machine of the thread is linked and too old to be asked.
    private func readSideChats(of target: ReadPageTarget) async throws -> [String: ThreadSummary]? {
        var found: [String: ThreadSummary] = [:], cursor: String?
        repeat {
            let cards = ReadCards()
            let page: LaunchedGroupPage
            do {
                page = try await readSheetPage(
                    environmentID: target.transportEnvironmentID, includesRemote: target.remoteMachineNodeID != nil,
                    projectPage: LiveGoatCoreClientProjections.parseJSONObject(
                        sideChatPageJson(parentId: target.wireThreadID, nodeId: target.remoteMachineNodeID, before: cursor)
                    ) ?? [:],
                    onCard: { if ($0["sideChatOf"] as? String)?.isEmpty == false { cards.add($0) } }
                )
            } catch GoatCoreError.rpcFailure(let message) where isEmptySideChatPage(errorMessage: message) {
                return found
            } catch let refusal as LiveStructuredRPCError where refusal.reason == LiveGroupsAndJobsStore.outdatedMachine {
                return nil
            }
            for item in page.threads where item.thread.sideChatOfThreadID.map(Self.ownID) == target.wireThreadID { found[Self.ownID(item.id)] = item.thread }
            // A live card that came after the page was made is newer.
            let old = Set(page.threads.filter { $0.sequence < heldReadTarget(scopedID: $0.id)?.sequence ?? 0 }.map { Self.ownID($0.id) })
            let fresh = cards.all.filter { card in (card["id"] as? String).map { !old.contains($0) } ?? false }
            if !fresh.isEmpty {
                frames.handleInboundFrame(
                    environmentID: target.transportEnvironmentID, rawJSON: "", preParsedRoot: ["type": "cards_changed", "cards": fresh],
                    machineNameLookup: machineDisplayName(for:)
                )
            }
            cursor = page.nextCursor == cursor ? nil : page.nextCursor
        } while cursor != nil
        return found
    }

    private static func ownID(_ id: String) -> String {
        let raw = HostScopedThreadID.rawThreadID(from: id)
        return parseRemoteThreadPrefix(raw)?.rawThreadID ?? raw
    }

    private static func hasConversation(_ thread: ThreadSummary) -> Bool {
        if !thread.previewText.isEmpty || thread.runState != .idle { return true }
        guard let asked = thread.lastPromptAt else { return false }
        return thread.createdAt.map { asked > $0 } ?? true
    }
}

public extension GoatCoreClientProtocol {
    /// What "Open side chat" and a bare /side open: the side chat the thread has, else a new one.
    func openSideChat(threadID: String) async throws -> ThreadSummary {
        if let existing = try await resumableSideChat(threadID: threadID) { return existing }
        return try await startSideChat(threadID: threadID, prompt: "")
    }
}
