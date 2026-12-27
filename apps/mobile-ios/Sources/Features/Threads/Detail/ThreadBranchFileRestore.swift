import Foundation

/// The branch flags of one host_status answer. A host that does not know a flag leaves it out, and that means no.
struct ThreadBranchHostSupport: Sendable, Equatable {
    /// The paired host serves rewind_branch and switch_branch for its own threads.
    var ownThreads = false
    /// It also forwards both to the machine that owns the thread.
    var relayedThreads = false
    /// It plans checkpoint restores, and takes one from a phone together with a rewind.
    var phoneFileRestore = false

    init(ownThreads: Bool = false, relayedThreads: Bool = false, phoneFileRestore: Bool = false) {
        self.ownThreads = ownThreads
        self.relayedThreads = relayedThreads
        self.phoneFileRestore = phoneFileRestore
    }

    init(hostStatus root: [String: Any]) {
        func serves(_ flag: String) -> Bool { MobileWireRoutingBridge.exactJSONBool(root[flag]) == true }
        ownThreads = serves("conversationBranching")
        relayedThreads = serves("remoteConversationBranching")
        // The host opened phone restores in the same release as relayed branching, so that flag stands for both.
        phoneFileRestore = relayedThreads && serves("checkpointRestorePlan")
    }

    /// Whether this build may name another machine in the branch frames. The shared routing table decides.
    static var routesRelayedFrames: Bool {
        ["rewind_branch", "switch_branch"].allSatisfy(MobileWireRoutingBridge.methodSupportsRemoteMachine)
    }
}

/// One entry of the turns list in a vcs_diff answer. Turn 0 is the folder before the first run.
struct ThreadCheckpointTurn: Sendable, Equatable {
    let turn: Int
    let runID: String?
    let isReady: Bool

    static func list(from root: [String: Any]) -> [ThreadCheckpointTurn] {
        let diff = (root["diff"] as? [String: Any]) ?? root
        return ((diff["turns"] as? [[String: Any]]) ?? []).compactMap { entry in
            guard let turn = entry["turn"] as? Int, turn >= 0 else { return nil }
            return ThreadCheckpointTurn(turn: turn, runID: entry["runId"] as? String, isReady: (entry["status"] as? String) == "ready")
        }
    }

    /// The checkpoint that holds the files as they were before the run started (web resolveRewindCheckpointTurn).
    /// The host refuses any other pairing.
    static func before(runID: String, in projection: ThreadBranchProjection, turns: [ThreadCheckpointTurn]) -> Int? {
        switch projection.parentByRunID[runID] {
        case .threadStart?: turns.contains { $0.turn == 0 && $0.isReady } ? 0 : nil
        case .run(let parent)?: turns.first { $0.turn > 0 && $0.isReady && $0.runID == parent }?.turn
        case nil: nil
        }
    }
}

/// What restoring a checkpoint would change (CheckpointRestorePlan). Nothing is written until the hash is sent back.
struct ThreadBranchRestorePlan: Sendable, Equatable {
    let turn: Int
    let hash: String
    let added: Int
    let edited: Int
    let deleted: Int
    /// Files changed outside GOAT that the restore would overwrite.
    let overwrites: Int
    /// Why the host will not apply this plan, such as a folder that is not the thread's own worktree.
    let blockedMessage: String?
    /// Every file by path, and whether the restore adds, changes or deletes it.
    var files: [File] = []
    var unifiedDiff = ""
    var isDiffCut = false

    struct File: Sendable, Equatable, Identifiable {
        enum Change: Sendable, Equatable { case added, edited, deleted }
        let path: String
        let change: Change
        /// Changed outside GOAT, so this restore loses an edit of the person.
        var losesOutsideEdit = false
        var id: String { path }
    }

    var fileCount: Int { added + edited + deleted }

    init(turn: Int, hash: String, added: Int = 0, edited: Int = 0, deleted: Int = 0, overwrites: Int = 0, blockedMessage: String? = nil) {
        (self.turn, self.hash, self.added, self.edited, self.deleted) = (turn, hash, added, edited, deleted)
        (self.overwrites, self.blockedMessage) = (overwrites, blockedMessage)
    }

    /// Reads a dry-run answer. A refusal is thrown, and so is an answer without a plan.
    init(turn: Int, root: [String: Any]) throws {
        let answer = root["answer"] ?? root["checkpointRestore"] ?? root
        if let refusal = ThreadBranchRestoreRefusal(answer: answer) { throw refusal }
        guard let plan = (answer as? [String: Any])?["plan"] as? [String: Any],
              let hash = plan["planHash"] as? String, !hash.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "The host returned no restore plan.")
        }
        func paths(_ key: String) -> [String] { ((plan[key] as? [[String: Any]]) ?? []).compactMap { $0["path"] as? String } }
        let created = paths("created"), modified = paths("modified"), deleted = paths("deleted")
        let outside = Set((plan["dirtyConflicts"] as? [String]) ?? [])
        self.init(
            turn: turn, hash: hash, added: created.count, edited: modified.count, deleted: deleted.count, overwrites: outside.count,
            blockedMessage: (plan["restoreBlocked"] as? [String: Any]).map { ($0["message"] as? String) ?? "" }
        )
        let listed = [(created, File.Change.added), (modified, .edited), (deleted, .deleted)].flatMap { paths, change in
            paths.map { File(path: $0, change: change, losesOutsideEdit: outside.contains($0)) }
        }
        // A lost edit is named even when no list of the plan has its file. Those come first.
        let unlisted = outside.subtracting(listed.map(\.path)).map { File(path: $0, change: .edited, losesOutsideEdit: true) }
        files = (listed + unlisted).sorted { ($0.losesOutsideEdit ? 0 : 1, $0.path) < ($1.losesOutsideEdit ? 0 : 1, $1.path) }
        unifiedDiff = (plan["unifiedDiff"] as? String) ?? ""
        isDiffCut = (plan["unifiedDiffTruncated"] as? Bool) ?? false
    }
}

/// The host refused a restore before any file changed.
struct ThreadBranchRestoreRefusal: LocalizedError, Sendable, Equatable {
    let message: String
    /// The files changed after the plan was made, so the plan has to be made again.
    let isStale: Bool

    var errorDescription: String? { message }

    init?(answer: Any?) {
        guard let answer = answer as? [String: Any], (answer["status"] as? String) == "refused" else { return nil }
        let refusal = answer["refusal"] as? [String: Any]
        message = (refusal?["message"] as? String) ?? ""
        isStale = (refusal?["reason"] as? String) == "stalePlan"
    }
}

/// The file half of an open edit. It starts switched off each time.
struct ThreadBranchFileRestore: Equatable {
    enum Plan: Equatable {
        case none
        case loading
        case ready(ThreadBranchRestorePlan)
        case failed(String)
    }

    /// The ready checkpoint from before the edited message. Nil hides the switch.
    var turn: Int?
    var isOn = false
    var plan = Plan.none
    /// Counts plan requests, so an answer to an older one is dropped.
    var request = 0

    var usablePlan: ThreadBranchRestorePlan? {
        guard isOn, case .ready(let plan) = plan, plan.blockedMessage == nil else { return nil }
        return plan
    }
}

extension LiveGoatCoreClient {
    func threadCheckpointTurns(threadID: String) async throws -> [ThreadCheckpointTurn] {
        ThreadCheckpointTurn.list(from: try await checkpointRPC("vcs_diff", threadID: threadID, fields: ["scope": "turn", "ignoreWhitespace": true]))
    }

    /// Asks what restoring the turn would change. The host writes nothing for a dry run.
    func planThreadCheckpointRestore(threadID: String, turn: Int) async throws -> ThreadBranchRestorePlan {
        let root = try await checkpointRPC("checkpoint_restore", threadID: threadID, fields: ["checkpointId": "turn:\(turn)", "dryRun": true])
        return try ThreadBranchRestorePlan(turn: turn, root: root)
    }

    private func checkpointRPC(_ method: String, threadID: String, fields: [String: Any]) async throws -> [String: Any] {
        let request = try branchRequest(method, threadID: threadID, fields: fields)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: request.environmentID, method: method, paramsJSON: request.paramsJSON,
            timeoutMs: ThreadBranchResend.timeoutMs(restoresFiles: false)
        )
        return LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
    }
}

@MainActor
extension ThreadDetailViewModel {
    /// Whether an edit may put files back here. A peer's thread also needs a plan request that can reach its machine.
    var canRestoreFilesWithRewind: Bool {
        canShowBranchControls && branchState.hostRestoresFiles
            && (branchState.isRelayedThread == false || MobileWireRoutingBridge.methodSupportsRemoteMachine("checkpoint_restore"))
    }

    /// Looks for the checkpoint the open edit pairs with. Without one, the sheet does not mention restoring at all.
    func loadRewindCheckpoint() async {
        guard canRestoreFilesWithRewind, let runID = branchState.pendingRewindRunID,
              let live = await ThreadDetailLiveAccess.states.state(for: self).resolve(client),
              let turns = try? await live.threadCheckpointTurns(threadID: inlineDiffScopedThreadID),
              branchState.pendingRewindRunID == runID else { return }
        branchState.fileRestore.turn = ThreadCheckpointTurn.before(runID: runID, in: branchState.projection, turns: turns)
    }

    /// Switching it on asks the host for a plan. The edit cannot be sent with files until that plan is here.
    func setRestoresFilesWithRewind(_ isOn: Bool) async {
        let state = branchState
        guard !state.isBranchMutating, let turn = state.fileRestore.turn else { return }
        state.fileRestore.isOn = isOn
        state.fileRestore.request += 1
        guard isOn else {
            state.fileRestore.plan = .none
            return
        }
        state.lastBranchError = nil
        await loadRestorePlan(turn: turn)
    }

    private func loadRestorePlan(turn: Int) async {
        let state = branchState
        let (request, runID) = (state.fileRestore.request, state.pendingRewindRunID)
        state.fileRestore.plan = .loading
        let plan: ThreadBranchFileRestore.Plan
        do {
            guard canRestoreFilesWithRewind, let live = await ThreadDetailLiveAccess.states.state(for: self).resolve(client) else {
                throw GoatCoreError.rpcFailure(message: ThreadBranchL10n.planFailed(GoatL10n.activeLocale))
            }
            plan = .ready(try await live.planThreadCheckpointRestore(threadID: inlineDiffScopedThreadID, turn: turn))
        } catch {
            plan = .failed(GoatCoreError.userFacingMessage(for: error, fallback: ThreadBranchL10n.planFailed(GoatL10n.activeLocale)))
        }
        guard state.fileRestore.request == request, state.fileRestore.isOn, state.pendingRewindRunID == runID else { return }
        state.fileRestore.plan = plan
    }

    /// Whether the open edit can be sent as it stands.
    var canSendRewindEdit: Bool {
        let state = branchState
        let hasText = !state.rewindEditedText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return hasText && state.pendingRewindRunID != nil && canUseBranchControls && !isRewindTargetReplaced
            && (!state.fileRestore.isOn || (canRestoreFilesWithRewind && state.fileRestore.usablePlan != nil))
    }

    /// Sends the open edit, with files only when the person saw their plan.
    @discardableResult
    func sendRewindEdit() async -> ThreadBranchSwitchResult? {
        let state = branchState
        guard canSendRewindEdit, let runID = state.pendingRewindRunID,
              ComposerSecretState.shared.allowsText(state.rewindEditedText.trimmingCharacters(in: .whitespacesAndNewlines), in: rewindSecretScope),
              await agreesToAIData(in: rewindSecretScope), state.pendingRewindRunID == runID
        else { return nil }
        let plan = state.fileRestore.usablePlan
        let text = state.rewindQuoted?.replacingBody(state.rewindEditedText) ?? state.rewindEditedText
        let result = await rewindBranch(targetRunID: runID, newText: text, restoring: plan, editing: state.rewindInputID)
        if result == nil, let plan, state.isRestorePlanStale, state.pendingRewindRunID == runID {
            state.fileRestore.request += 1
            await loadRestorePlan(turn: plan.turn)
        }
        return result
    }
}
