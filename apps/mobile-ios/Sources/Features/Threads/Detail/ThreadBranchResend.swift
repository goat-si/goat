import Foundation

/// The request IDs of edits whose answer was lost, by what was asked. The same edit sent again names the same request: when the
/// first one did run, the machine answers it again and makes no second version (`unsettledRewindKeys`,
/// apps/web/src/timeline/branchActions.ts). An ID stays until its outcome is known, also after the screen closed.
@MainActor
final class ThreadBranchResend {
    struct Edit: Hashable {
        let threadID: String
        let runID: String
        let text: String?
        let turn: Int?
        let planHash: String?
        /// The edited message, when the run may have several.
        var inputID: String?
    }

    static let shared = ThreadBranchResend()
    private var requestIDs: [Edit: String] = [:]

    func requestID(for edit: Edit) -> String {
        if let known = requestIDs[edit] { return known }
        let id = UUID().uuidString
        requestIDs[edit] = id
        return id
    }

    /// Every try of this message is answered now: a rewind that ran hides the message, and a refusal ran nothing.
    func settle(_ edit: Edit) { requestIDs[edit] = nil }

    /// Another text for the same message is still without an answer.
    func hasOtherTry(than edit: Edit) -> Bool {
        requestIDs.keys.contains { $0.threadID == edit.threadID && $0.runID == edit.runID && $0 != edit }
    }

    /// The host may commit the files and start a session before it answers. The web waits this long too.
    nonisolated static func timeoutMs(restoresFiles: Bool) -> UInt64 { restoresFiles ? 165_000 : 120_000 }

    /// The machine may have done it: nothing came back, or it says that it cannot tell.
    nonisolated static func isUnanswered(_ error: any Error) -> Bool {
        if error is CancellationError { return true }
        if let refusal = error as? LiveStructuredRPCError {
            return ["unknown_outcome", "timeout", "remote_unreachable"].contains(refusal.reason)
        }
        if case GoatCoreError.environmentOffline? = error as? GoatCoreError { return true }
        return error.localizedDescription.lowercased().contains("timed out")
    }
}

@MainActor
extension ThreadDetailViewModel {
    /// The edited message is no longer on the active branch, so this edit, or another one, already replaced it.
    var isRewindTargetReplaced: Bool {
        branchState.pendingRewindRunID.map(branchState.projection.hiddenRunIDs.contains) ?? false
    }

    /// An earlier try with another text got no answer. Reads the thread first: when that try ran, a second one would make one
    /// more version and run the prompt again.
    func isAnsweredByEarlierTry(_ edit: ThreadBranchResend.Edit) async -> Bool {
        guard ThreadBranchResend.shared.hasOtherTry(than: edit) else { return false }
        await refreshSilently(afterSave: false)
        await refreshBranchProjection()
        return branchState.projection.hiddenRunIDs.contains(edit.runID)
    }

    /// The thread that has this run. A fork shows the conversation before it, and those replies belong to the thread it came from.
    func forkSourceThreadID(runID: String?) async -> String {
        guard let runID, let live = await ThreadDetailLiveAccess.states.state(for: self).resolve(client),
              let owner = live.inheritedRunOwner(threadID: inlineDiffScopedThreadID, machineID: machineID, runID: runID) else { return actionThreadID }
        let known = actionThreadID, raw = HostScopedThreadID.rawThreadID(from: known)
        let source = LiveGoatCoreClient.parseRemoteThreadPrefix(raw).map { "goat2-remote:\($0.nodeID):\(owner)" } ?? owner
        return HostScopedThreadID.environmentID(from: known).map { HostScopedThreadID.format(environmentID: $0, threadID: source) } ?? source
    }
}

extension LiveGoatCoreClient {
    /// The ancestor whose log holds the run, or nil for a run of the thread itself.
    func inheritedRunOwner(threadID: String, machineID: String?, runID: String) -> String? {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID),
              let page = historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID) else { return nil }
        func holds(_ lines: Any?) -> Bool { ((lines as? [[String: Any]]) ?? []).contains { ($0["runId"] as? String) == runID } }
        guard !holds(page.lines) else { return nil }
        return page.inheritedSegments.first { holds($0["lines"]) || holds($0["contextLines"]) }?["threadId"] as? String
    }
}
