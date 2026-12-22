import Foundation
import Observation

/// One hunk action the person asked for.
struct ThreadReviewHunkRequest: Sendable, Equatable, Identifiable {
    var id: String { "\(hunkID)|\(action.rawValue)" }
    let hunkID: String
    let path: String
    let action: GitPatchApplyAction
    let file: ThreadReviewRawFile
    let hunk: ThreadReviewRawHunk
    /// True when the hunk is numbered from HEAD, so staging it needs its place in the index.
    let isNumberedFromHead: Bool
}

/// Stage, unstage and revert for single hunks (WEB/changes/HunkActionsMenu.tsx). One request runs at a time,
/// Revert asks first, and every finished action can be undone with the same patch applied the other way.
@MainActor
@Observable
final class ThreadReviewHunkActionModel {
    enum Notice: Equatable {
        case done(action: GitPatchApplyAction, path: String, undoPatch: String)
        case failed(String)
    }

    let thread: GoatThreadRef
    private(set) var runningHunkID: String?
    private(set) var isUndoing = false
    private(set) var pendingRevert: ThreadReviewHunkRequest?
    private(set) var notice: Notice?

    @ObservationIgnored private let patchClient: (any GoatGitInitPatchClientProtocol)?
    @ObservationIgnored private let diffClient: (any GoatThreadReviewDiffClientProtocol)?
    @ObservationIgnored private var indexes: [String: (diff: String, index: ThreadReviewPatchIndex)] = [:]

    init(thread: GoatThreadRef, client: any GoatCoreClientProtocol) {
        self.thread = thread
        self.patchClient = client as? any GoatGitInitPatchClientProtocol
        self.diffClient = client as? any GoatThreadReviewDiffClientProtocol
    }

    var isBusy: Bool { runningHunkID != nil || isUndoing }

    /// packages/goat2-client/src/shared/hunkPatch.ts SCOPE_ACTIONS. Other scopes compare recorded snapshots,
    /// so a hunk there has no index or working tree to act on.
    static func scopeActions(_ kind: ThreadReviewSectionKind) -> [GitPatchApplyAction] {
        switch kind {
        case .workingTree, .unstaged: [.stage, .revert]
        case .staged: [.unstage]
        case .turn, .branchRange: []
        }
    }

    func patchIndex(for section: ThreadReviewSectionPayload) -> ThreadReviewPatchIndex? {
        guard let diff = section.diff else { return nil }
        if let cached = indexes[section.id], cached.diff == diff { return cached.index }
        let index = ThreadReviewPatchIndex(diff: diff)
        indexes[section.id] = (diff, index)
        return index
    }

    /// The actions each hunk row offers, keyed by the row's id.
    func requests(
        for file: ReviewRenderableFile, in section: ThreadReviewSectionPayload, canWrite: Bool
    ) -> [String: [ThreadReviewHunkRequest]] {
        let actions = Self.scopeActions(section.kind).filter { $0 != .stage || diffClient != nil }
        guard canWrite, patchClient != nil, !actions.isEmpty,
              let raw = patchIndex(for: section)?.rawFile(for: file), raw.allowsHunkPatches else { return [:] }
        let hunkIDs = file.rows.compactMap { row -> String? in
            if case .hunk(let hunk) = row { return hunk.id }
            return nil
        }
        var result: [String: [ThreadReviewHunkRequest]] = [:]
        for (hunkID, hunk) in zip(hunkIDs, raw.hunks) where !hunk.hasUndecodableText {
            result[hunkID] = actions.map {
                ThreadReviewHunkRequest(
                    hunkID: hunkID, path: file.path, action: $0, file: raw, hunk: hunk,
                    isNumberedFromHead: section.kind == .workingTree
                )
            }
        }
        return result
    }

    /// Runs the action, or asks first when it changes the working tree.
    func choose(_ request: ThreadReviewHunkRequest, onApplied: @MainActor () async -> Void) async {
        guard !isBusy else { return }
        if request.action == .revert {
            pendingRevert = request
        } else {
            await run(request, onApplied: onApplied)
        }
    }

    func cancelRevert() {
        pendingRevert = nil
    }

    func confirmRevert(_ request: ThreadReviewHunkRequest, onApplied: @MainActor () async -> Void) async {
        pendingRevert = nil
        await run(request, onApplied: onApplied)
    }

    func undo(onApplied: @MainActor () async -> Void) async {
        guard !isBusy, let patchClient, case .done(let action, _, let patch) = notice else { return }
        isUndoing = true
        defer { isUndoing = false }
        do {
            _ = try await patchClient.gitApplyPatch(thread: thread, patch: patch, action: Self.inverse(of: action))
            notice = nil
            await onApplied()
        } catch {
            notice = .failed(error.localizedDescription)
        }
    }

    func dismissNotice() {
        notice = nil
    }

    static func inverse(of action: GitPatchApplyAction) -> GitPatchApplyAction {
        switch action {
        case .stage: .unstage
        case .unstage: .stage
        case .revert: .reapply
        case .reapply: .revert
        }
    }

    private func run(_ request: ThreadReviewHunkRequest, onApplied: @MainActor () async -> Void) async {
        guard !isBusy, let patchClient else { return }
        runningHunkID = request.hunkID
        notice = nil
        defer { runningHunkID = nil }
        do {
            var shift = 0
            if request.action == .stage, request.isNumberedFromHead {
                guard let found = try await stagedShift(for: request) else {
                    notice = .failed(ThreadReviewHunkL10n.alreadyStaged())
                    return
                }
                shift = found
            }
            guard let patch = ThreadReviewHunkPatch.make(
                file: request.file, hunk: request.hunk, action: request.action, indexShift: shift
            ) else {
                notice = .failed(GitInitPatchL10n.patchStale())
                return
            }
            _ = try await patchClient.gitApplyPatch(thread: thread, patch: patch, action: request.action)
            notice = .done(action: request.action, path: request.path, undoPatch: patch)
            await onApplied()
        } catch {
            notice = .failed(error.localizedDescription)
        }
    }

    /// Reads the index right before staging. An uncommitted hunk is numbered from HEAD and stays listed after it
    /// is staged, so its place in the index is only known from what is staged now.
    private func stagedShift(for request: ThreadReviewHunkRequest) async throws -> Int? {
        guard let diffClient, let path = request.file.path else { return nil }
        guard let section = try await diffClient.loadStagedReviewSection(thread: thread, onlyPath: path) else { return 0 }
        guard !section.truncated, let diff = section.diff else {
            throw GoatCoreError.rpcFailure(message: ThreadReviewHunkL10n.stagedTooLarge())
        }
        let staged = ThreadReviewPatchIndex(diff: diff).files(at: path)
        guard let file = staged.first else {
            // Listed as staged but absent from the patch: its place in the index is unknown.
            return section.files?.contains { $0.path == path } == true ? nil : 0
        }
        guard staged.count == 1, file.changeType == .change, !file.isMalformed, !file.isBinary else { return nil }
        return ThreadReviewHunkPatch.indexShift(for: request.hunk, stagedHunks: file.hunks)
    }
}
