import Foundation
import Observation
import SwiftUI

// MARK: - Branch Models (`crates/goat2-contracts/src/branch.rs`)

public enum ThreadBranchExecutionMode: String, Sendable, Equatable {
    case nativeFork = "native_fork"
    case nativeResume = "native_resume"
    case contextCarryover = "context_carryover"
    case freshRoot = "fresh_root"
    case unknown

    public init(wireValue: String) {
        self = ThreadBranchExecutionMode(rawValue: wireValue.lowercased()) ?? .unknown
    }
}

public struct ThreadBranchSwitchResult: Sendable, Equatable {
    public let threadID: String
    public let seq: UInt64
    public let activeHeadRunID: String?
    public let executionMode: ThreadBranchExecutionMode
    public let switched: Bool
    public let inputID: String?

    public init(
        threadID: String,
        seq: UInt64,
        activeHeadRunID: String?,
        executionMode: ThreadBranchExecutionMode,
        switched: Bool,
        inputID: String? = nil
    ) {
        self.threadID = threadID
        self.seq = seq
        self.activeHeadRunID = activeHeadRunID
        self.executionMode = executionMode
        self.switched = switched
        self.inputID = inputID
    }
}

// MARK: - Protocol & Live Client RPCs ("rewind_branch", "switch_branch")

public protocol GoatThreadBranchClientProtocol: Sendable {
    /// restoreCheckpointTurn also puts the workspace files back to that turn. The host takes it only with the hash of the
    /// plan the person saw (planThreadCheckpointRestore).
    func rewindThreadBranch(
        threadID: String,
        targetRunID: String,
        newText: String?,
        restoreCheckpointTurn: Int?,
        expectedPlanHash: String?
    ) async throws -> ThreadBranchSwitchResult

    /// The host runs one rewind per request ID and answers it again, so a try after a lost answer names the first one's.
    func rewindThreadBranch(
        threadID: String,
        targetRunID: String,
        newText: String?,
        restoreCheckpointTurn: Int?,
        expectedPlanHash: String?,
        clientRequestID: String
    ) async throws -> ThreadBranchSwitchResult

    /// `editedInputID` names the message whose text is replaced, because one run can carry several.
    func rewindThreadBranch(
        threadID: String, targetRunID: String, newText: String?, restoreCheckpointTurn: Int?, expectedPlanHash: String?,
        clientRequestID: String, editedInputID: String?
    ) async throws -> ThreadBranchSwitchResult

    func switchThreadBranch(
        threadID: String,
        targetRunID: String
    ) async throws -> ThreadBranchSwitchResult
}

extension GoatThreadBranchClientProtocol {
    public func rewindThreadBranch(
        threadID: String, targetRunID: String, newText: String?, restoreCheckpointTurn: Int?, expectedPlanHash: String?,
        clientRequestID _: String
    ) async throws -> ThreadBranchSwitchResult {
        try await rewindThreadBranch(
            threadID: threadID, targetRunID: targetRunID, newText: newText, restoreCheckpointTurn: restoreCheckpointTurn,
            expectedPlanHash: expectedPlanHash
        )
    }

    public func rewindThreadBranch(
        threadID: String, targetRunID: String, newText: String?, restoreCheckpointTurn: Int?, expectedPlanHash: String?,
        clientRequestID: String, editedInputID _: String?
    ) async throws -> ThreadBranchSwitchResult {
        try await rewindThreadBranch(
            threadID: threadID, targetRunID: targetRunID, newText: newText, restoreCheckpointTurn: restoreCheckpointTurn,
            expectedPlanHash: expectedPlanHash, clientRequestID: clientRequestID
        )
    }
}

extension LiveGoatCoreClient: GoatThreadBranchClientProtocol {
    /// Sends ClientFrame::RewindBranch. Fields a host may not know yet (machine, restoreCheckpointTurn) are left out
    /// unless they are needed, and the controls that need them stay hidden until the host says it takes them.
    public func rewindThreadBranch(
        threadID: String,
        targetRunID: String,
        newText: String? = nil,
        restoreCheckpointTurn: Int? = nil,
        expectedPlanHash: String? = nil
    ) async throws -> ThreadBranchSwitchResult {
        try await rewindThreadBranch(
            threadID: threadID, targetRunID: targetRunID, newText: newText, restoreCheckpointTurn: restoreCheckpointTurn,
            expectedPlanHash: expectedPlanHash, clientRequestID: UUID().uuidString
        )
    }

    public func rewindThreadBranch(
        threadID: String, targetRunID: String, newText: String?, restoreCheckpointTurn: Int?, expectedPlanHash: String?,
        clientRequestID: String
    ) async throws -> ThreadBranchSwitchResult {
        try await rewindThreadBranch(
            threadID: threadID, targetRunID: targetRunID, newText: newText, restoreCheckpointTurn: restoreCheckpointTurn,
            expectedPlanHash: expectedPlanHash, clientRequestID: clientRequestID, editedInputID: nil
        )
    }

    public func rewindThreadBranch(
        threadID: String, targetRunID: String, newText: String?, restoreCheckpointTurn: Int?, expectedPlanHash: String?,
        clientRequestID: String, editedInputID: String?
    ) async throws -> ThreadBranchSwitchResult {
        let cleanRunID = targetRunID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanRunID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Target run ID is required to rewind.")
        }
        var fields: [String: Any] = ["targetRunId": cleanRunID]
        if let cleanText = newText?.trimmingCharacters(in: .whitespacesAndNewlines), !cleanText.isEmpty {
            fields["newText"] = cleanText
        }
        if let restoreCheckpointTurn {
            fields["restoreCheckpointTurn"] = restoreCheckpointTurn
            if let expectedPlanHash { fields["expectedPlanHash"] = expectedPlanHash }
        }
        // An older host refuses a frame with a field it does not know. Every try of one rewind is the same frame.
        if let editedInputID, fields["newText"] != nil, let target = try? resolveReadPageTarget(threadID: threadID, machineID: nil),
           await quotedSendForm(requestID: clientRequestID, environmentID: target.transportEnvironmentID) == .field {
            fields["editedInputId"] = editedInputID
        }
        return try await sendBranchFrame(
            "rewind_branch", threadID: threadID, fields: fields, clientRequestID: clientRequestID,
            timeoutMs: ThreadBranchResend.timeoutMs(restoresFiles: restoreCheckpointTurn != nil)
        )
    }

    /// Sends ClientFrame::SwitchBranch.
    public func switchThreadBranch(
        threadID: String,
        targetRunID: String
    ) async throws -> ThreadBranchSwitchResult {
        let cleanRunID = targetRunID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanRunID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Target run ID is required to switch branches.")
        }
        return try await sendBranchFrame("switch_branch", threadID: threadID, fields: ["targetRunId": cleanRunID])
    }

    private func sendBranchFrame(
        _ method: String, threadID: String, fields: [String: Any], clientRequestID: String = UUID().uuidString,
        timeoutMs: UInt64 = LiveGoatCoreClient.defaultRpcTimeoutMs
    ) async throws -> ThreadBranchSwitchResult {
        let request = try branchRequest(method, threadID: threadID, fields: fields)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: request.environmentID,
            method: method,
            paramsJSON: request.paramsJSON,
            clientRequestID: clientRequestID,
            timeoutMs: timeoutMs
        )
        let parsed = try Self.parseBranchSwitchedResult(rawJSON: raw, fallbackThreadID: request.wireThreadID)
        notifyThreadChanged(environmentID: request.environmentID, rawThreadID: request.wireThreadID)
        return parsed
    }

    /// Where a branch frame goes and what it carries. A peer's thread goes through its hub with "machine", and only when the
    /// client's routing table can carry that frame to another machine.
    func branchRequest(
        _ method: String, threadID: String, fields: [String: Any],
        carriesMachine: (String) -> Bool = MobileWireRoutingBridge.methodSupportsRemoteMachine
    ) throws -> (environmentID: String, wireThreadID: String, paramsJSON: String) {
        guard !HostScopedThreadID.rawThreadID(from: threadID).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread identifier is required.")
        }
        let unavailable = GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Branch rewind and switching are not available on this thread's machine."))
        guard !threadID.contains("goat2-fleet-remote:") else { throw unavailable }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var params = fields
        params["threadId"] = target.wireThreadID
        if let machine = target.remoteMachineWire {
            guard carriesMachine(method) else { throw unavailable }
            params["machine"] = machine
        }
        let isAttached = lock.withLock { socketIDByEnv[target.transportEnvironmentID] != nil }
        guard isAttached else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Branch rewind and switching need a connection to this thread's machine."))
        }
        return (target.transportEnvironmentID, target.wireThreadID, LiveGoatCoreClientProjections.encodeJSON(params))
    }

    /// Whether the paired host itself owns the thread, or relays it from a peer. Nil while the owner is not known.
    func isThreadRelayed(threadID: String, machineID: String?) -> Bool? {
        guard !threadID.contains("goat2-fleet-remote:"),
              let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return nil }
        return target.remoteMachineWire != nil
    }

    /// The thread's loaded log lines, oldest first.
    func loadedThreadLines(threadID: String, machineID: String?) -> [[String: Any]] {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return [] }
        return historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID)?.lines ?? []
    }

    /// A refresh landed too far ahead, and the lines between are still on their way.
    func missesThreadLines(threadID: String, machineID: String?) -> Bool {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return false }
        return historyPages.hasGap(scopedThreadID: target.cacheScopedID)
    }

    /// What the thread's host (the hub, for a peer's thread) says it serves, now and each time it changes. Nil while there is
    /// no host to ask. The stream moves to the next socket by itself after a reconnect.
    func branchHostSupport(threadID: String, machineID: String?) -> AsyncStream<ThreadBranchHostSupport>? {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return nil }
        return openLiveSubscriptionStream(
            environmentID: target.transportEnvironmentID, subscribeType: "subscribe_host_status",
            subIDPrefix: "sub-branching", acceptedFrameTypes: ["host_status"]
        ) { _, _, _, root, _ in ThreadBranchHostSupport(hostStatus: root) }
    }

    private static func parseBranchSwitchedResult(
        rawJSON: String?,
        fallbackThreadID: String
    ) throws -> ThreadBranchSwitchResult {
        guard let rawJSON,
              let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else {
            throw GoatCoreError.rpcFailure(message: "Invalid branch switch response from host.")
        }
        let payload = (root["value"] as? [String: Any]) ?? root
        // The host changed nothing: not the files, and not the conversation either.
        if let refusal = ThreadBranchRestoreRefusal(answer: payload["checkpointRestore"]) { throw refusal }
        let branchObj = (payload["branchSwitched"] as? [String: Any]) ?? payload
        let modeRaw = (branchObj["executionMode"] as? String) ?? "context_carryover"
        return ThreadBranchSwitchResult(
            threadID: (branchObj["threadId"] as? String) ?? fallbackThreadID,
            seq: LiveGoatCoreClientProjections.uint64Value(branchObj["seq"]) ?? 0,
            activeHeadRunID: (branchObj["activeHeadRunId"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            executionMode: ThreadBranchExecutionMode(wireValue: modeRaw),
            switched: (branchObj["switched"] as? Bool) ?? true,
            inputID: (branchObj["inputId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        )
    }
}

protocol MobileThreadBranchForwarding: GoatCoreClientProtocol, GoatThreadBranchClientProtocol {}
extension CutoverGatedGoatCoreClient: MobileThreadBranchForwarding {}
extension DeferredLiveGoatCoreClient: MobileThreadBranchForwarding {}

extension MobileThreadBranchForwarding {
    public func rewindThreadBranch(
        threadID: String,
        targetRunID: String,
        newText: String?,
        restoreCheckpointTurn: Int?,
        expectedPlanHash: String?
    ) async throws -> ThreadBranchSwitchResult {
        try await mobileLiveClient(self).rewindThreadBranch(
            threadID: threadID,
            targetRunID: targetRunID,
            newText: newText,
            restoreCheckpointTurn: restoreCheckpointTurn,
            expectedPlanHash: expectedPlanHash
        )
    }

    public func switchThreadBranch(
        threadID: String,
        targetRunID: String
    ) async throws -> ThreadBranchSwitchResult {
        try await mobileLiveClient(self).switchThreadBranch(
            threadID: threadID,
            targetRunID: targetRunID
        )
    }

    public func rewindThreadBranch(
        threadID: String, targetRunID: String, newText: String?, restoreCheckpointTurn: Int?, expectedPlanHash: String?,
        clientRequestID: String
    ) async throws -> ThreadBranchSwitchResult {
        try await mobileLiveClient(self).rewindThreadBranch(
            threadID: threadID, targetRunID: targetRunID, newText: newText, restoreCheckpointTurn: restoreCheckpointTurn,
            expectedPlanHash: expectedPlanHash, clientRequestID: clientRequestID
        )
    }

    public func rewindThreadBranch(
        threadID: String, targetRunID: String, newText: String?, restoreCheckpointTurn: Int?, expectedPlanHash: String?,
        clientRequestID: String, editedInputID: String?
    ) async throws -> ThreadBranchSwitchResult {
        try await mobileLiveClient(self).rewindThreadBranch(
            threadID: threadID, targetRunID: targetRunID, newText: newText, restoreCheckpointTurn: restoreCheckpointTurn,
            expectedPlanHash: expectedPlanHash, clientRequestID: clientRequestID, editedInputID: editedInputID
        )
    }
}

// MARK: - ThreadDetailViewModel Branch Controller & Extension

@Observable
@MainActor
public final class ThreadBranchState {
    public internal(set) var isBranchMutating = false
    public internal(set) var lastBranchResult: ThreadBranchSwitchResult?
    public internal(set) var lastBranchError: String?
    public var pendingRewindRunID: String?
    public var rewindEditedText: String = ""
    /// The message as it was sent. Its quote is not part of what can be edited.
    var rewindQuoted: GoatQuotedText?
    /// What the editor opened with.
    var rewindOriginalText = ""
    /// The host's ID of the message being edited.
    var rewindInputID: String?
    @ObservationIgnored var composerMentions = ComposerMentionText()
    var projection = ThreadBranchProjection.empty
    /// The paired host relays this thread from a peer. Nil until the owner is known.
    var isRelayedThread: Bool?
    /// host_status.conversationBranching, for the paired host's own threads.
    var hostSupportsBranching = false
    /// host_status.remoteConversationBranching, for threads it relays.
    var hostRelaysBranching = false
    /// The host lets a phone put files back while it rewinds.
    var hostRestoresFiles = false
    /// The file half of an open edit.
    var fileRestore = ThreadBranchFileRestore()
    /// The last send was refused because the files changed after their plan was made.
    var isRestorePlanStale = false
    /// The user message whose fork is being made.
    var forkingMessageID: String?
    /// Pages the search for the active branch has read since the branch went missing.
    @ObservationIgnored var searchedPages = 0
    @ObservationIgnored var lastVisible: (input: ThreadDetailSnapshot, projection: ThreadBranchProjection, output: ThreadDetailSnapshot)?

    public init() {}
}

@MainActor
extension ThreadDetailViewModel {
    private static let branchStates = ThreadDetailSideStates { ThreadBranchState() }

    public var branchState: ThreadBranchState { Self.branchStates.state(for: self) }

    /// Whether Edit and the switcher show at all: the host serves branching for this thread and is connected.
    var canShowBranchControls: Bool {
        let state = branchState
        let isServed = switch state.isRelayedThread {
        case false?: state.hostSupportsBranching
        case true?: state.hostRelaysBranching
        case nil: false
        }
        return isServed && client is any GoatThreadBranchClientProtocol && !isMachineOffline
    }

    /// Whether they can be used now. They stay visible but disabled while a turn runs, as on the web.
    public var canUseBranchControls: Bool {
        canShowBranchControls && !isStreamingActive && !branchState.isBranchMutating && !isRevertingCheckpoint
    }

    func refreshBranchProjection() async {
        _ = await ThreadDetailLiveAccess.states.state(for: self).resolve(client)
        applyBranchProjection()
    }

    /// Reads the loaded log again: one page of lines, or more in a thread its reader paged back.
    func applyBranchProjection() {
        guard let live = ThreadDetailLiveAccess.states.state(for: self).client else { return }
        let state = branchState
        let scopedID = inlineDiffScopedThreadID
        let lines = live.loadedThreadLines(threadID: scopedID, machineID: machineID)
        // While lines are missing above these, the tree of before says more than one made of the newest lines.
        let waits = state.projection != .empty && live.missesThreadLines(threadID: scopedID, machineID: machineID)
            && !lines.contains { $0["type"] as? String == "branch.switched" }
        if !waits {
            let next = ThreadBranchProjection.project(lines: lines)
            if state.projection != next { state.projection = next }
        }
        applyThreadRoute(from: live)
    }

    private func applyThreadRoute(from live: LiveGoatCoreClient) {
        let isRelayed = live.isThreadRelayed(threadID: inlineDiffScopedThreadID, machineID: machineID)
        if branchState.isRelayedThread != isRelayed { branchState.isRelayedThread = isRelayed }
    }

    /// Asks the host what it serves. With keepsWatching it stays subscribed until the task is cancelled: the first answer can
    /// come long after the thread opened, before the host knows its own flags, or never, when no socket was attached yet.
    func refreshBranchSupport(keepsWatching: Bool = false, retryAfter: Duration = .seconds(2)) async {
        guard client is any GoatThreadBranchClientProtocol else { return }
        repeat {
            if let live = await ThreadDetailLiveAccess.states.state(for: self).resolve(client),
               let answers = live.branchHostSupport(threadID: inlineDiffScopedThreadID, machineID: machineID) {
                for await support in answers {
                    guard !Task.isCancelled else { return }
                    applyBranchSupport(support, routesRelayedFrames: ThreadBranchHostSupport.routesRelayedFrames)
                    applyThreadRoute(from: live)
                    if !keepsWatching { return }
                }
            }
            guard keepsWatching, !Task.isCancelled else { return }
            try? await Task.sleep(for: retryAfter)
        } while !Task.isCancelled
    }

    /// routesRelayedFrames is false while this build's routing table refuses to name another machine in a branch frame.
    func applyBranchSupport(_ support: ThreadBranchHostSupport, routesRelayedFrames: Bool) {
        let state = branchState
        let relays = support.relayedThreads && routesRelayedFrames
        if state.hostSupportsBranching != support.ownThreads { state.hostSupportsBranching = support.ownThreads }
        if state.hostRelaysBranching != relays { state.hostRelaysBranching = relays }
        if state.hostRestoresFiles != support.phoneFileRestore { state.hostRestoresFiles = support.phoneFileRestore }
    }

    /// Pages the search below reads on its own. Nobody asked for them, so a rewind to a turn far back does not read the whole
    /// thread; the feed keeps its "Load earlier" control for the rest.
    static let maxBranchSearchPages = 10

    /// Pages back until the active branch's own turns are loaded. Stops at the page limit and when the host has no more. The
    /// screen calls this again for each page, so the count outlives one call.
    func loadActiveBranch() async {
        if !branchState.projection.isActiveBranchMissing { branchState.searchedPages = 0 }
        while branchState.projection.isActiveBranchMissing, hasMoreHistory, !Task.isCancelled,
              branchState.searchedPages < Self.maxBranchSearchPages {
            branchState.searchedPages += 1
            guard await loadOlderHistory() else { return }
            await refreshBranchProjection()
        }
    }

    /// The feed's messages on the active branch, queued ones last.
    var branchVisibleMessages: [ThreadMessageItem] { feedDetail.map(branchVisibleDetail)?.messages ?? [] }

    /// Keeps the last result, so scrolling and typing hand the feed the same arrays instead of filtering again.
    func branchVisibleDetail(_ detail: ThreadDetailSnapshot) -> ThreadDetailSnapshot {
        let state = branchState
        let projection = state.projection
        guard projection.hasBranches else { return detail }
        if let last = state.lastVisible, last.projection == projection, last.input == detail { return last.output }
        let output = projection.visible(detail)
        state.lastVisible = (detail, projection, output)
        return output
    }

    /// The run an edit of this message replaces, or nil when the message cannot be edited here.
    func branchEditRunID(forMessageID id: String) -> String? {
        let projection = branchState.projection
        guard canShowBranchControls, projection.editableMessageIDs.contains(id),
              let runID = projection.runIDByMessageID[id], !projection.hiddenRunIDs.contains(runID) else { return nil }
        return runID
    }

    func branchSiblings(forMessageID id: String) -> ThreadBranchSiblings? {
        let projection = branchState.projection
        guard canShowBranchControls, !projection.steerMessageIDs.contains(id), let runID = projection.runIDByMessageID[id] else { return nil }
        return projection.siblingsByRunID[runID]
    }

    /// Where a fork of this message starts: after the run before it, so the message itself becomes the new thread's draft
    /// (web deriveMessageForkTargets). Nil for a message that did not start a run of this thread.
    func messageForkPoint(forMessageID id: String) -> ThreadMessageForkPoint? {
        let projection = branchState.projection
        guard canForkThread, !projection.steerMessageIDs.contains(id), let runID = projection.runIDByMessageID[id],
              !projection.hiddenRunIDs.contains(runID) else { return nil }
        return switch projection.parentByRunID[runID] {
        case .run(let parent)?: .afterRun(parent)
        case .threadStart?: .firstMessage
        case nil: hasMoreHistory ? .needsHistory : nil
        }
    }

    /// Forks the conversation before the message into a new thread with the message as its draft.
    @discardableResult
    func forkBeforeMessage(id: String, text: String, quote: GoatQuotedMessage? = nil, worktree: ThreadForkWorktreeOptions? = nil) async -> ThreadSummary? {
        let state = branchState
        guard forkingRunID == nil, state.forkingMessageID == nil else { return nil }
        state.forkingMessageID = id
        defer { state.forkingMessageID = nil }
        while messageForkPoint(forMessageID: id) == .needsHistory {
            guard await loadOlderHistory() else { break }
            await refreshBranchProjection()
        }
        guard case .afterRun(let runID)? = messageForkPoint(forMessageID: id) else {
            let locale = GoatL10n.activeLocale
            let isFirst = messageForkPoint(forMessageID: id) == .firstMessage
            sessionActionAlert = ComposerAlert(
                title: ThreadBranchL10n.forkFailed(locale),
                message: isFirst ? ThreadBranchL10n.forkFirstMessage(locale) : ThreadBranchL10n.forkNotLoaded(locale)
            )
            return nil
        }
        guard let forked = await forkThread(runID: runID, worktree: worktree) else { return nil }
        saveForkDraft(ThreadUserMessageText.draft(text), quote: quote, for: forked)
        return forked
    }

    /// Saved under the id the thread opens with. The composer reads it when the new thread's screen is built.
    private func saveForkDraft(_ text: String, quote: GoatQuotedMessage?, for forked: ThreadSummary) {
        guard let draftStore, !text.isEmpty || quote != nil else { return }
        var ref = GoatThreadRef(
            environmentId: forked.machineID.isEmpty ? resolvedComposerEnvironmentID : forked.machineID, threadId: forked.id
        )
        if case .resolved(let opened)? = resolveLinkedThread?(forked.id, ref.environmentId, threadID) { ref = opened }
        let key = ComposerDraftStore.key(environmentID: ref.environmentId, threadID: ref.threadId)
        guard draftStore.draft(for: key) == nil else { return }
        draftStore.setDraft(text, attachments: [], quote: .some(quote), for: key, pruneUnlisted: false)
        draftStore.postDraftChange(for: key, hydrated: true)
    }

    public func beginRewindEdit(targetRunID: String, originalText: String) {
        guard canUseBranchControls else { return }
        branchState.lastBranchError = nil
        branchState.fileRestore = ThreadBranchFileRestore()
        branchState.pendingRewindRunID = targetRunID
        let quoted = GoatQuotedText.read(originalText, quote: nil, hasAttachments: false)
        branchState.rewindOriginalText = ThreadUserMessageText.draft(quoted.body)
        branchState.rewindEditedText = branchState.rewindOriginalText
        branchState.rewindQuoted = quoted
        branchState.rewindInputID = nil
    }

    public func cancelRewindEdit() {
        guard !branchState.isBranchMutating else { return }
        branchState.pendingRewindRunID = nil
        branchState.rewindEditedText = ""
        branchState.lastBranchError = nil
        branchState.fileRestore = ThreadBranchFileRestore()
    }

    @discardableResult
    public func rewindBranch(
        targetRunID: String,
        newText: String? = nil
    ) async -> ThreadBranchSwitchResult? {
        await rewindBranch(targetRunID: targetRunID, newText: newText, restoring: nil)
    }

    func rewindBranch(
        targetRunID: String, newText: String?, restoring plan: ThreadBranchRestorePlan?, editing inputID: String? = nil
    ) async -> ThreadBranchSwitchResult? {
        let state = branchState
        guard !state.isBranchMutating, !isRevertingCheckpoint, !isStreamingActive else { return nil }
        guard let branchClient = client as? any GoatThreadBranchClientProtocol else {
            let msg = GoatL10n.sourceText("Branch rewind is unavailable on this host.")
            state.lastBranchError = msg
            sessionActionAlert = ComposerAlert(title: ThreadBranchL10n.rewindFailed(GoatL10n.activeLocale), message: msg)
            return nil
        }
        let words: String?
        do {
            words = try newText.map { try ComposerContextWire.prepare($0, for: .rewindBranch).text }
        } catch {
            state.lastBranchError = error.localizedDescription
            return nil
        }
        state.isBranchMutating = true
        state.lastBranchError = nil
        state.isRestorePlanStale = false
        defer { state.isBranchMutating = false }
        let edit = ThreadBranchResend.Edit(
            threadID: inlineDiffScopedThreadID, runID: targetRunID,
            text: words, turn: plan?.turn, planHash: plan?.hash,
            inputID: inputID
        )
        if await isAnsweredByEarlierTry(edit) {
            state.lastBranchError = ThreadDetailCopy.resendReplaced()
            return nil
        }
        let requestID = ThreadBranchResend.shared.requestID(for: edit)
        do {
            let result = try await branchClient.rewindThreadBranch(
                threadID: edit.threadID,
                targetRunID: edit.runID,
                newText: edit.text,
                restoreCheckpointTurn: edit.turn,
                expectedPlanHash: edit.planHash,
                clientRequestID: requestID,
                editedInputID: edit.inputID
            )
            ThreadBranchResend.shared.settle(edit)
            state.lastBranchResult = result
            state.pendingRewindRunID = nil
            state.rewindEditedText = ""
            state.fileRestore = ThreadBranchFileRestore()
            await refreshSilently()
            await refreshBranchProjection()
            return result
        } catch {
            let isUnanswered = ThreadBranchResend.isUnanswered(error)
            if !isUnanswered { ThreadBranchResend.shared.settle(edit) }
            let isStale = (error as? ThreadBranchRestoreRefusal)?.isStale ?? false
            state.isRestorePlanStale = isStale
            let msg = isUnanswered ? ThreadDetailCopy.resendUnconfirmed(by: openMachineName)
                : isStale ? ThreadBranchL10n.planStale(GoatL10n.activeLocale)
                : GoatCoreError.userFacingMessage(for: error, fallback: ThreadBranchL10n.rewindFailed(GoatL10n.activeLocale))
            state.lastBranchError = msg
            // The edit sheet shows the error itself. An alert would sit behind it.
            if state.pendingRewindRunID == nil {
                sessionActionAlert = ComposerAlert(title: ThreadBranchL10n.rewindFailed(GoatL10n.activeLocale), message: msg)
            }
            return nil
        }
    }

    @discardableResult
    public func switchBranch(targetRunID: String) async -> ThreadBranchSwitchResult? {
        let state = branchState
        guard !state.isBranchMutating, !isRevertingCheckpoint, !isStreamingActive else { return nil }
        guard let branchClient = client as? any GoatThreadBranchClientProtocol else {
            let msg = GoatL10n.sourceText("Branch switching is unavailable on this host.")
            state.lastBranchError = msg
            sessionActionAlert = ComposerAlert(title: ThreadBranchL10n.switchFailed(GoatL10n.activeLocale), message: msg)
            return nil
        }
        state.isBranchMutating = true
        state.lastBranchError = nil
        defer { state.isBranchMutating = false }
        do {
            let result = try await branchClient.switchThreadBranch(
                threadID: inlineDiffScopedThreadID,
                targetRunID: targetRunID
            )
            state.lastBranchResult = result
            await refreshSilently()
            await refreshBranchProjection()
            return result
        } catch {
            let msg = GoatCoreError.userFacingMessage(for: error, fallback: ThreadBranchL10n.switchFailed(GoatL10n.activeLocale))
            state.lastBranchError = msg
            sessionActionAlert = ComposerAlert(title: ThreadBranchL10n.switchFailed(GoatL10n.activeLocale), message: msg)
            return nil
        }
    }
}

enum ThreadMessageForkPoint: Equatable {
    case afterRun(String)
    /// The run before it is on a page that is not loaded yet.
    case needsHistory
    case firstMessage
}

// MARK: - Branch Switcher Pill UI (`< 1 / 2 >`)

public struct ThreadBranchSwitcherPillView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let siblings: [String]
    let currentIndex: Int
    let isBusy: Bool
    let onSwitch: (String) -> Void

    public init(
        siblings: [String],
        currentIndex: Int,
        isBusy: Bool,
        onSwitch: @escaping (String) -> Void
    ) {
        self.siblings = siblings
        self.currentIndex = currentIndex
        self.isBusy = isBusy
        self.onSwitch = onSwitch
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if siblings.count > 1, siblings.indices.contains(currentIndex) {
            HStack(spacing: 4) {
                Button {
                    let prev = currentIndex - 1
                    if siblings.indices.contains(prev) { onSwitch(siblings[prev]) }
                } label: {
                    Image(systemName: "chevron.left")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(currentIndex > 0 ? palette.foreground.color : palette.foregroundMuted.color.opacity(0.4))
                        .frame(width: 22, height: 22)
                        .contentShape(Rectangle().inset(by: -11))
                }
                .disabled(isBusy || currentIndex <= 0)
                .accessibilityLabel(GoatL10n.sourceText("Previous branch", locale: effectiveLocale))

                Text("\(currentIndex + 1) / \(siblings.count)")
                    .font(.caption2.weight(.medium).monospacedDigit())
                    .foregroundStyle(palette.foregroundMuted.color)

                Button {
                    let next = currentIndex + 1
                    if siblings.indices.contains(next) { onSwitch(siblings[next]) }
                } label: {
                    Image(systemName: "chevron.right")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(currentIndex + 1 < siblings.count ? palette.foreground.color : palette.foregroundMuted.color.opacity(0.4))
                        .frame(width: 22, height: 22)
                        .contentShape(Rectangle().inset(by: -11))
                }
                .disabled(isBusy || currentIndex + 1 >= siblings.count)
                .accessibilityLabel(GoatL10n.sourceText("Next branch", locale: effectiveLocale))
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(palette.card.color)
            .clipShape(Capsule())
            .buttonStyle(.plain)
        }
    }
}
