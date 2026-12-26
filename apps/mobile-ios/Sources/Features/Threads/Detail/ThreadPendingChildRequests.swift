import Foundation
import Observation

/// The thread cards a client holds, subagent children included.
public protocol ThreadChildRequestsClient: Sendable {
    func threadCards() async throws -> [ThreadSummary]
    /// A child's latest lines, read once. Loading it as an open thread would subscribe to it, and the client keeps only a
    /// few thread subscriptions, so several waiting children could push out the thread on screen.
    func childThreadMessages(threadID: String, machineID: String?) async throws -> [ThreadMessageItem]
}

/// The waiting children of one thread and the state of the cards they were read from.
struct ThreadWaitingChildren: Sendable, Equatable {
    var threads: [ThreadSummary]
    /// Nil when the client cannot tell whether its cards changed.
    var cardsRevision: UInt64?
}

/// Finds a thread's waiting children without handing every machine's cards to the caller. A workspace change names no
/// machine, and the thread on screen asks after each one.
protocol ThreadWaitingChildrenClient: Sendable {
    /// Nil when no card changed since `revision`.
    func waitingChildren(of parentThreadID: String, machines: Set<String>, since revision: UInt64?) async throws -> ThreadWaitingChildren?
}

/// RN `childThreadInputsAtom` (`packages/client-runtime/src/state/threadShell.ts:355-399`): every subagent below a thread
/// that waits on a person, on that thread's machine. Provider-native subagents ask on their parent and have no card.
enum ThreadChildRequestSelection {
    /// For a client that only lists its cards. Not isolated, so the walk stays off the main actor.
    static func waitingChildren(
        of parentThreadID: String, machines: Set<String>, client: any GoatCoreClientProtocol
    ) async throws -> ThreadWaitingChildren {
        let cards = if let source = client as? any ThreadChildRequestsClient {
            try await source.threadCards()
        } else {
            try await client.loadWorkspaceSnapshot().threads
        }
        return ThreadWaitingChildren(
            threads: waitingDescendants(parentThreadID: parentThreadID, environmentIDs: machines, in: cards), cardsRevision: nil
        )
    }

    static func waitingDescendants(parentThreadID: String, environmentIDs: Set<String>, in threads: [ThreadSummary]) -> [ThreadSummary] {
        func inner(_ id: String) -> String {
            let raw = HostScopedThreadID.rawThreadID(from: id)
            return LiveGoatCoreClient.parseRemoteThreadPrefix(raw)?.rawThreadID ?? raw
        }
        var children: [String: [ThreadSummary]] = [:]
        for thread in threads where environmentIDs.contains(thread.machineID) {
            guard let parent = thread.parentThreadID, !parent.isEmpty else { continue }
            children[inner(parent), default: []].append(thread)
        }
        var queue = [inner(parentThreadID)], seen = Set(queue), waiting: [ThreadSummary] = []
        while let parent = queue.popLast() {
            for child in children[parent] ?? [] where seen.insert(inner(child.id)).inserted {
                queue.append(inner(child.id))
                if [.approval, .input, .request].contains(child.status) { waiting.append(child) }
            }
        }
        return waiting.sorted { $0.id < $1.id }
    }
}

/// Approvals and questions of the threads below the open one, answered in place on the child's thread and machine
/// (RN `ChildThreadApprovals.tsx`; RN opens the child for a question, here it is answered from the parent too).
@Observable
@MainActor
final class ThreadChildRequestsModel {
    struct Approval: Identifiable, Equatable {
        let childThreadID: String
        let machineID: String
        let title: String
        let card: ThreadInlineApprovalCard
        let child: ThreadSummary
        var id: String { "\(childThreadID)\u{0}\(card.decisionID)" }
    }

    struct Question: Identifiable, Equatable {
        let childThreadID: String
        let machineID: String
        let title: String
        let card: ThreadAskRequestCard
        let child: ThreadSummary
        var id: String { "\(childThreadID)\u{0}\(card.decisionID)" }
    }

    private struct Loaded {
        let approvals: [Approval]
        let questions: [Question]
    }

    /// The last complete look at the cards. While it still holds, a workspace change is over after one number compare.
    private struct Seen: Equatable {
        let scope: String
        let machines: Set<String>
        let cardsRevision: UInt64
    }

    private var order: [String] = []
    private var loadedByChild: [String: Loaded] = [:]
    /// The status and time of the card each child was read at.
    @ObservationIgnored private var signatures: [String: String] = [:]
    @ObservationIgnored private var seen: Seen?
    @ObservationIgnored private var staleChildIDs: Set<String> = []
    @ObservationIgnored private var scopeKey: String?
    @ObservationIgnored private var isRefreshing = false
    @ObservationIgnored private var needsRefresh = false
    /// Requests being answered, or answered and still listed by the child's thread.
    private(set) var busyIDs: Set<String> = []
    /// Requests the host reported as settled elsewhere.
    private(set) var closedIDs: Set<String> = []
    private(set) var errorsByID: [String: String] = [:]
    var drafts: [String: [String: ThreadUserInputDraftAnswer]] = [:]

    var approvals: [Approval] { order.flatMap { loadedByChild[$0]?.approvals ?? [] } }
    var questions: [Question] { order.flatMap { loadedByChild[$0]?.questions ?? [] } }

    /// Reads the waiting children again. Calls made while one runs are folded into one more pass.
    func refresh(for viewModel: ThreadDetailViewModel) async {
        if isRefreshing {
            needsRefresh = true
            return
        }
        isRefreshing = true
        defer { isRefreshing = false }
        repeat {
            needsRefresh = false
            await load(for: viewModel)
        } while needsRefresh
    }

    private func load(for viewModel: ThreadDetailViewModel) async {
        guard case .loaded(let detail) = viewModel.loadState else { return }
        let scope = viewModel.loadTaskKey
        if scope != scopeKey {
            scopeKey = scope
            seen = nil
            keep([])
        }
        let source = viewModel.client as? any ThreadChildRequestsClient
        let remote = LiveGoatCoreClient.parseRemoteThreadPrefix(HostScopedThreadID.rawThreadID(from: viewModel.threadID))
        let machines = Set([detail.summary.machineID, remote?.nodeID].compactMap { $0 })
        // A child still to be read again has to be looked at even when no card changed.
        let since = staleChildIDs.isEmpty && seen?.scope == scope && seen?.machines == machines ? seen?.cardsRevision : nil
        let found: ThreadWaitingChildren
        do {
            if let finder = viewModel.client as? any ThreadWaitingChildrenClient {
                guard let changed = try await finder.waitingChildren(of: viewModel.threadID, machines: machines, since: since) else { return }
                found = changed
            } else {
                found = try await ThreadChildRequestSelection.waitingChildren(
                    of: viewModel.threadID, machines: machines, client: viewModel.client
                )
            }
        } catch {
            GoatCoreLog.info("Child requests could not be listed: \(error.localizedDescription)")
            return
        }
        guard scope == viewModel.loadTaskKey else { return }
        let waiting = found.threads
        for child in waiting {
            let signature = "\(child.status.rawValue)|\(child.updatedAt?.timeIntervalSince1970 ?? 0)"
            let stale = staleChildIDs.remove(child.id) != nil
            if !stale, loadedByChild[child.id] != nil, signatures[child.id] == signature { continue }
            do {
                let messages: [ThreadMessageItem]
                if let source {
                    messages = try await source.childThreadMessages(threadID: child.id, machineID: child.machineID)
                } else {
                    messages = try await viewModel.client.loadThreadDetail(threadID: child.id, machineID: child.machineID).messages
                }
                guard scope == viewModel.loadTaskKey else {
                    if stale { staleChildIDs.insert(child.id) }
                    return
                }
                signatures[child.id] = signature
                loadedByChild[child.id] = Loaded(
                    approvals: ThreadPendingRequests.approvals(in: messages).map {
                        Approval(childThreadID: child.id, machineID: child.machineID, title: child.title, card: $0, child: child)
                    },
                    questions: ThreadPendingRequests.questions(in: messages).map {
                        Question(childThreadID: child.id, machineID: child.machineID, title: child.title, card: $0, child: child)
                    }
                )
            } catch {
                // What was already shown stays; the next change reads the child again.
                staleChildIDs.insert(child.id)
                GoatCoreLog.info("A child thread's requests could not be read: \(error.localizedDescription)")
            }
        }
        guard scope == viewModel.loadTaskKey else { return }
        keep(waiting.map(\.id))
        seen = found.cardsRevision.map { Seen(scope: scope, machines: machines, cardsRevision: $0) }
    }

    /// Drops what belongs to children that no longer wait. Each value is written only when it changes, because every write
    /// redraws the cards.
    private func keep(_ childIDs: [String]) {
        let kept = Set(childIDs)
        staleChildIDs.formIntersection(kept)
        signatures = signatures.filter { kept.contains($0.key) }
        if order != childIDs { order = childIDs }
        if loadedByChild.keys.contains(where: { !kept.contains($0) }) {
            loadedByChild = loadedByChild.filter { kept.contains($0.key) }
        }
        let open = Set(approvals.map(\.id) + questions.map(\.id))
        if !busyIDs.isSubset(of: open) { busyIDs.formIntersection(open) }
        if !closedIDs.isSubset(of: open) { closedIDs.formIntersection(open) }
        if errorsByID.keys.contains(where: { !open.contains($0) }) { errorsByID = errorsByID.filter { open.contains($0.key) } }
        if drafts.keys.contains(where: { !open.contains($0) }) { drafts = drafts.filter { open.contains($0.key) } }
    }

    func respond(_ approval: Approval, action: InboxDecisionAction, for viewModel: ThreadDetailViewModel) async {
        guard approval.card.canRespond else { return }
        await send(approval.id, childThreadID: approval.childThreadID, for: viewModel) {
            if let scoped = viewModel.client as? any ThreadDetailResendActionsClient {
                try await scoped.resolveThreadApprovalRequest(
                    threadID: approval.childThreadID, machineID: approval.machineID,
                    requestID: approval.card.decisionID, action: action
                )
            } else {
                try await viewModel.client.resolveDecision(decisionID: approval.card.decisionID, action: action)
            }
        }
    }

    func answer(_ question: Question, answers: [String: ThreadUserInputAnswer], for viewModel: ThreadDetailViewModel) async {
        guard question.card.canRespond, question.card.questions.allSatisfy({ !$0.required || answers[$0.id] != nil }),
              await viewModel.agreesToAIData(in: SecretAnswerText.scope(question.card.decisionID, in: "child of \(viewModel.draftKey)"))
        else { return }
        let wire = ThreadDetailViewModel.normalizedQuestionAnswers(answers, for: question.card)
        await send(question.id, childThreadID: question.childThreadID, for: viewModel) {
            if let scoped = viewModel.client as? any ThreadDetailResendActionsClient {
                try await scoped.answerThreadQuestionRequest(
                    threadID: question.childThreadID, machineID: question.machineID,
                    requestID: question.card.decisionID, answers: wire
                )
            } else {
                try await viewModel.client.answerDecision(decisionID: question.card.decisionID, answers: wire)
            }
        }
    }

    func dismiss(_ question: Question, for viewModel: ThreadDetailViewModel) async {
        guard question.card.dismissible else { return }
        await send(question.id, childThreadID: question.childThreadID, for: viewModel) {
            if let scoped = viewModel.client as? any ThreadDetailResendActionsClient {
                try await scoped.dismissThreadQuestionRequest(
                    threadID: question.childThreadID, machineID: question.machineID, requestID: question.card.decisionID
                )
            } else {
                try await viewModel.client.dismissDecisionQuestion(decisionID: question.card.decisionID)
            }
        }
    }

    private func send(
        _ id: String, childThreadID: String, for viewModel: ThreadDetailViewModel, _ operation: () async throws -> Void
    ) async {
        guard !busyIDs.contains(id), !closedIDs.contains(id) else { return }
        busyIDs.insert(id)
        errorsByID[id] = nil
        do {
            try await operation()
        } catch {
            busyIDs.remove(id)
            if ThreadDetailViewModel.isRequestSettledError(error) {
                closedIDs.insert(id)
            } else {
                errorsByID[id] = error.localizedDescription
            }
            return
        }
        // The card stays locked until the child's thread drops the request (RN `ChildApproval` holds its busy lock).
        staleChildIDs.insert(childThreadID)
        await refresh(for: viewModel)
    }
}

extension LiveGoatCoreClient: ThreadChildRequestsClient {
    public func threadCards() async throws -> [ThreadSummary] { frames.liveThreads() }

    public func childThreadMessages(threadID: String, machineID: String?) async throws -> [ThreadMessageItem] {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        // A waiting request is at the tail of its thread, so the latest page holds it.
        let page = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "read_page",
            paramsJSON: buildReadPageParamsJSON(
                target: target, before: UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger),
                limit: ThreadHistoryPageMerger.defaultPageLimit
            )
        )
        return LiveGoatCoreClientProjections.projectThreadPage(json: page, activeMarkdownOverride: nil).messages
    }
}

extension LiveGoatCoreClientFrames {
    /// The cards of these machines, each thread once, in no order. `liveThreads` would copy and sort the whole fleet, and any
    /// card change on any machine empties its cache.
    func threadCards(onMachines machines: Set<String>) -> [ThreadSummary] {
        lock.withLock {
            var best: [String: CardEntry] = [:]
            for cards in cardsByEnv.values {
                for entry in cards.values where machines.contains(entry.summary.machineID) {
                    if let current = best[entry.summary.id], !Self.shouldPreferCard(entry, over: current) { continue }
                    best[entry.summary.id] = entry
                }
            }
            return best.values.map(\.summary)
        }
    }
}

extension LiveGoatCoreClient: ThreadWaitingChildrenClient {
    func waitingChildren(of parentThreadID: String, machines: Set<String>, since revision: UInt64?) async throws -> ThreadWaitingChildren? {
        // Read before the cards: a card that changes in between only makes the next look read them again.
        let current = frames.cardsRevisionSnapshot
        guard current != revision else { return nil }
        let waiting = ThreadChildRequestSelection.waitingDescendants(
            parentThreadID: parentThreadID, environmentIDs: machines, in: frames.threadCards(onMachines: machines)
        )
        return ThreadWaitingChildren(threads: waiting, cardsRevision: current)
    }
}

extension CutoverGatedGoatCoreClient: ThreadChildRequestsClient {
    public func threadCards() async throws -> [ThreadSummary] {
        try await ensureCutoverAllowed(operation: "listing child threads")
        guard let source = underlying as? any ThreadChildRequestsClient else {
            return try await underlying.loadWorkspaceSnapshot().threads
        }
        return try await source.threadCards()
    }

    public func childThreadMessages(threadID: String, machineID: String?) async throws -> [ThreadMessageItem] {
        try await ensureCutoverAllowed(operation: "reading a child thread")
        guard let source = underlying as? any ThreadChildRequestsClient else {
            return try await underlying.loadThreadDetail(threadID: threadID, machineID: machineID).messages
        }
        return try await source.childThreadMessages(threadID: threadID, machineID: machineID)
    }
}

extension CutoverGatedGoatCoreClient: ThreadWaitingChildrenClient {
    func waitingChildren(of parentThreadID: String, machines: Set<String>, since revision: UInt64?) async throws -> ThreadWaitingChildren? {
        try await ensureCutoverAllowed(operation: "listing child threads")
        guard let source = underlying as? any ThreadWaitingChildrenClient else {
            return try await ThreadChildRequestSelection.waitingChildren(of: parentThreadID, machines: machines, client: underlying)
        }
        return try await source.waitingChildren(of: parentThreadID, machines: machines, since: revision)
    }
}

extension DeferredLiveGoatCoreClient: ThreadChildRequestsClient {
    public func threadCards() async throws -> [ThreadSummary] {
        let resolved = resolveForPenPairing()
        guard let source = resolved as? any ThreadChildRequestsClient else {
            return try await resolved.loadWorkspaceSnapshot().threads
        }
        return try await source.threadCards()
    }

    public func childThreadMessages(threadID: String, machineID: String?) async throws -> [ThreadMessageItem] {
        let resolved = resolveForPenPairing()
        guard let source = resolved as? any ThreadChildRequestsClient else {
            return try await resolved.loadThreadDetail(threadID: threadID, machineID: machineID).messages
        }
        return try await source.childThreadMessages(threadID: threadID, machineID: machineID)
    }
}

extension DeferredLiveGoatCoreClient: ThreadWaitingChildrenClient {
    func waitingChildren(of parentThreadID: String, machines: Set<String>, since revision: UInt64?) async throws -> ThreadWaitingChildren? {
        let resolved = resolveForPenPairing()
        guard let source = resolved as? any ThreadWaitingChildrenClient else {
            return try await ThreadChildRequestSelection.waitingChildren(of: parentThreadID, machines: machines, client: resolved)
        }
        return try await source.waitingChildren(of: parentThreadID, machines: machines, since: revision)
    }
}
