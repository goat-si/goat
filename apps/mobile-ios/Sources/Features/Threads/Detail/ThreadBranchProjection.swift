import Foundation

/// Sibling runs at one branch point, for the `< 1 / 2 >` switcher (web `BranchSiblingInfo`, `branchTree.ts:7-18`).
public struct ThreadBranchSiblings: Sendable, Equatable {
    public let runID: String
    /// 1-based position of `runID` among its siblings.
    public let index: Int
    public let siblings: [String]

    public var total: Int { siblings.count }
    public var previousRunID: String? { index > 1 ? siblings[index - 2] : nil }
    public var nextRunID: String? { index < siblings.count ? siblings[index] : nil }
}

/// What a run continues from. A run whose parent is on a page that is not loaded has none of these.
enum ThreadBranchParent: Sendable, Equatable {
    case threadStart
    case run(String)
}

/// The thread's branch tree, read from its raw log lines (web `projectThreadBranches`, `packages/goat2-client/src/branchTree.ts`).
/// The page projection drops `branch.switched` and shows every branch, so this also names what the active branch leaves out.
struct ThreadBranchProjection: Sendable, Equatable {
    static let empty = ThreadBranchProjection()

    var hasBranches = false
    var activeHeadRunID: String?
    var activeRunIDs: Set<String> = []
    var siblingsByRunID: [String: ThreadBranchSiblings] = [:]
    /// The branch to return to when the thread is rewound and no new message was sent yet.
    var rejoinRunID: String?
    /// The run each of this thread's own inputs started or steered.
    var runIDByMessageID: [String: String] = [:]
    /// Inputs a person wrote that started a run of this thread. Steers and agent, automation or inherited messages are not here.
    var editableMessageIDs: Set<String> = []
    /// Runs known to sit on another branch. A run the loaded page does not know is never listed.
    var hiddenRunIDs: Set<String> = []
    var hiddenMessageIDs: Set<String> = []
    /// The loaded page has nothing of the active branch, only turns of the one that was left.
    var isActiveBranchMissing = false
    var steerMessageIDs: Set<String> = []
    /// What each loaded run continues from. Known for a thread without branches too.
    var parentByRunID: [String: ThreadBranchParent] = [:]
    /// Inputs seen in the log. The feed can lend a queued input the run before it, so the map above wins over the feed.
    var knownInputIDs: Set<String> = []

    static func project(lines: [[String: Any]]) -> ThreadBranchProjection {
        var tree = ThreadBranchTreeBuilder()
        for line in lines { tree.read(line) }
        return tree.projection()
    }

    private func hides(messageID: String, runID: String?) -> Bool {
        if hiddenMessageIDs.contains(messageID) { return true }
        if knownInputIDs.contains(messageID) { return false }
        return runID.map(hiddenRunIDs.contains) ?? false
    }

    /// The loaded thread with only its active branch, for the feed, Find and the scroll target. While that branch is not
    /// loaded the thread stays as it is: hiding the rest would leave a blank page that cannot scroll to older turns.
    func visible(_ detail: ThreadDetailSnapshot) -> ThreadDetailSnapshot {
        guard hasBranches, !isActiveBranchMissing, !(hiddenRunIDs.isEmpty && hiddenMessageIDs.isEmpty) else { return detail }
        var removedIDs = hiddenMessageIDs
        let entries = detail.feed?.entries.filter { entry in
            let hidden: Bool = switch entry {
            case .message(let message): hides(messageID: message.id, runID: message.runID)
            case .activity(let activity): activity.runID.map(hiddenRunIDs.contains) ?? false
            case .item(let item): item.runID.map(hiddenRunIDs.contains) ?? false
            }
            if hidden { removedIDs.insert(entry.id) }
            return !hidden
        }
        let feed = detail.feed.map { source in
            ThreadFeedSource(
                entries: entries ?? [],
                latestRun: source.latestRun.flatMap { hiddenRunIDs.contains($0.runID) ? nil : $0 },
                activeWorkStartedAt: source.activeWorkStartedAt,
                runlessWorkActive: source.runlessWorkActive
            )
        }
        let messages = detail.messages.filter { !removedIDs.contains($0.id) }
        // A rewind to the start really is empty. Any other branch has turns, so an empty result means they are not loaded.
        if messages.isEmpty, feed?.entries.isEmpty ?? true, activeHeadRunID != nil { return detail }
        return ThreadDetailSnapshot(
            summary: detail.summary, messages: messages,
            activeModelLabel: detail.activeModelLabel, composerConfig: detail.composerConfig,
            availableModels: detail.availableModels, autocompleteItems: detail.autocompleteItems,
            outboxEntries: detail.outboxEntries, isStreamingActive: detail.isStreamingActive,
            isMachineOffline: detail.isMachineOffline, runState: detail.runState, connection: detail.connection,
            pendingApprovalSupportsFeedback: detail.pendingApprovalSupportsFeedback,
            attachmentCapabilities: detail.attachmentCapabilities, providerSlashCommands: detail.providerSlashCommands,
            sideChatAllowed: detail.sideChatAllowed, feed: feed, workspaceRoot: detail.workspaceRoot,
            hasMoreHistory: detail.hasMoreHistory, oldestHistorySeq: detail.oldestHistorySeq,
            hostQueuedInputs: detail.hostQueuedInputs, hostQueueRevision: detail.hostQueueRevision,
            heldNativeTurnID: detail.heldNativeTurnID, openResendRequests: detail.openResendRequests
        )
    }
}

/// One pass over the log lines, oldest first.
private struct ThreadBranchTreeBuilder {
    private enum Parent: Hashable {
        case root
        case run(String)
        /// The page starts here, so the parent is not loaded.
        case unknown
    }

    private struct Node {
        var parent: Parent
        var lastActiveSeq: UInt64
        let order: Int
    }

    private var nodes: [String: Node] = [:]
    private var activeHead: String?
    /// False until a line says where the thread stands. A page can start in the middle of a thread.
    private var headIsKnown = false
    private var hasBranches = false
    private var runByInput: [String: String] = [:]
    private var headByInput: [String: String?] = [:]
    private var personInputs: Set<String> = []
    private var steers: Set<String> = []
    /// Runs with finished work on this page. Start and finish lines alone draw nothing in the feed.
    private var runsWithItems: Set<String> = []

    mutating func read(_ line: [String: Any]) {
        let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) ?? 0
        let runID = Self.text(line["runId"])
        let inputID = Self.text(line["inputId"])
        switch (line["type"] as? String) ?? "" {
        case "thread.created":
            headIsKnown = true
        case "checkpoint":
            guard let state = (line["fold"] as? [String: Any])?["branchState"] as? [String: Any] else { return }
            hasBranches = true
            if activeHead == nil { activeHead = Self.text(state["activeHeadRunId"]) }
            headIsKnown = true
        case "branch.switched":
            hasBranches = true
            activeHead = Self.text(line["activeHeadRunId"])
            headIsKnown = true
            // The rewind names the turn it replaces and that turn's parent, which a partial page may not have loaded.
            if let replaced = Self.text(line["rewoundBeforeRunId"]), nodes[replaced].map({ $0.parent == .unknown }) ?? true {
                let parent = activeHead.map(Parent.run) ?? .root
                if nodes[replaced] == nil { addNode(replaced, parent: parent, seq: 0) } else { nodes[replaced]?.parent = parent }
            }
            if let activeHead { touch(activeHead, seq) }
        case "run.started":
            guard let runID else { return }
            for id in (line["inputIds"] as? [String]) ?? [] {
                runByInput[id] = runID
                // The host queued a steer the running turn did not take, and it started this turn instead.
                steers.remove(id)
            }
            if nodes[runID] == nil { addNode(runID, parent: headParent, seq: seq) } else { touch(runID, seq) }
            activeHead = runID
            headIsKnown = true
        case "input.accepted":
            guard let inputID else { return }
            headByInput[inputID] = .some(activeHead)
            if LiveGoatCoreClientProjections.resolveInputAttribution(entry: line, inherited: nil).attribution == .human {
                personInputs.insert(inputID)
            }
        case "input.steering":
            if let inputID { steers.insert(inputID) }
        case "input.delivered":
            guard let inputID, let runID, (line["outcome"] as? String) == "accepted" else { return }
            runByInput[inputID] = runID
            // How the input was delivered decides. Every message is accepted with mode "steer" when it is sent to an idle
            // thread too, so the mode says nothing about whether it changed a running turn.
            if (line["as"] as? String) == "steer" { steers.insert(inputID) } else { steers.remove(inputID) }
        case "item.completed":
            guard let runID else { return }
            runsWithItems.insert(runID)
            adoptRunningTurn(runID, seq)
            readUserMessage(line["item"] as? [String: Any], runID: runID)
        case "run.accepted":
            if let runID { adoptRunningTurn(runID, seq) }
        case "run.finished":
            guard let runID else { return }
            adoptRunningTurn(runID, seq)
            touch(runID, seq)
        default:
            break
        }
    }

    private var headParent: Parent {
        guard headIsKnown else { return .unknown }
        return activeHead.map(Parent.run) ?? .root
    }

    private mutating func addNode(_ runID: String, parent: Parent, seq: UInt64) {
        nodes[runID] = Node(parent: parent, lastActiveSeq: seq, order: nodes.count)
    }

    private mutating func touch(_ runID: String, _ seq: UInt64) {
        guard let node = nodes[runID], seq > node.lastActiveSeq else { return }
        nodes[runID]?.lastActiveSeq = seq
    }

    /// A page that starts inside a turn has that turn's work but not its `run.started`.
    private mutating func adoptRunningTurn(_ runID: String, _ seq: UInt64) {
        guard !headIsKnown, nodes[runID] == nil else { return }
        addNode(runID, parent: .unknown, seq: seq)
        activeHead = runID
        headIsKnown = true
    }

    /// Engines that echo the prompt show the echo in place of `input.accepted`, under the same id.
    private mutating func readUserMessage(_ item: [String: Any]?, runID: String) {
        guard let item, (item["type"] as? String) == "user_message",
              let id = Self.text(item["messageId"]) ?? Self.text(item["id"]), runByInput[id] == nil else { return }
        runByInput[id] = runID
        guard headByInput[id] == nil else { return }
        if ["steer", "promoted_queued_to_steer"].contains((item["inputIntent"] as? String) ?? "") { steers.insert(id) }
        if LiveGoatCoreClientProjections.resolveInputAttribution(entry: item, inherited: nil).attribution == .human {
            personInputs.insert(id)
        }
    }

    func projection() -> ThreadBranchProjection {
        var result = ThreadBranchProjection()
        result.runIDByMessageID = runByInput
        result.steerMessageIDs = steers
        result.knownInputIDs = Set(runByInput.keys).union(headByInput.keys)
        result.editableMessageIDs = Set(personInputs.filter { id in
            !steers.contains(id) && runByInput[id].map { nodes[$0] != nil } ?? false
        })
        result.parentByRunID = nodes.compactMapValues { node in
            switch node.parent {
            case .root: .threadStart
            case .run(let id): .run(id)
            case .unknown: nil
            }
        }
        guard hasBranches else { return result }
        result.hasBranches = true
        result.activeHeadRunID = activeHead

        let ordered = nodes.sorted { $0.value.order < $1.value.order }
        var lastActive = nodes.mapValues(\.lastActiveSeq)
        for (id, node) in ordered.reversed() {
            guard case .run(let parent) = node.parent, let own = lastActive[id], let current = lastActive[parent] else { continue }
            lastActive[parent] = max(own, current)
        }
        var children: [Parent: [String]] = [:]
        for (id, node) in ordered where node.parent != .unknown { children[node.parent, default: []].append(id) }

        var cursor = activeHead
        while let id = cursor, result.activeRunIDs.insert(id).inserted {
            if case .run(let parent)? = nodes[id]?.parent { cursor = parent } else { cursor = nil }
        }
        for id in result.activeRunIDs {
            guard let parent = nodes[id]?.parent, let siblings = children[parent], siblings.count > 1,
                  let position = siblings.firstIndex(of: id) else { continue }
            result.siblingsByRunID[id] = ThreadBranchSiblings(runID: id, index: position + 1, siblings: siblings)
        }

        func latestChild(of parent: Parent) -> String? {
            children[parent]?.max { a, b in
                let (seqA, seqB) = (lastActive[a] ?? 0, lastActive[b] ?? 0)
                return seqA == seqB ? (nodes[a]?.order ?? 0) < (nodes[b]?.order ?? 0) : seqA < seqB
            }
        }
        var leaf = latestChild(of: activeHead.map(Parent.run) ?? .root)
        var visited: Set<String> = []
        while let id = leaf, visited.insert(id).inserted, let next = latestChild(of: .run(id)) { leaf = next }
        result.rejoinRunID = leaf

        result.hiddenRunIDs = Set(nodes.keys).subtracting(result.activeRunIDs)
        let hiddenRuns = result.hiddenRunIDs
        let drawnRuns = runsWithItems.union(headByInput.keys.compactMap { runByInput[$0] })
        result.isActiveBranchMissing = !hiddenRuns.isEmpty && activeHead.map { !drawnRuns.contains($0) } ?? false
        if result.isActiveBranchMissing, result.rejoinRunID == nil {
            // Nothing of the active branch is here to switch from, so the way back is the newest turn on the page.
            result.rejoinRunID = ordered.last { hiddenRuns.contains($0.key) }?.key
        }
        result.hiddenMessageIDs = result.knownInputIDs.filter { id in
            if let run = runByInput[id] { return hiddenRuns.contains(run) }
            // An input no run took yet belongs to the branch it was written on.
            return (headByInput[id] ?? nil).map(hiddenRuns.contains) ?? false
        }
        return result
    }

    private static func text(_ value: Any?) -> String? {
        guard let trimmed = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
        return trimmed
    }
}
