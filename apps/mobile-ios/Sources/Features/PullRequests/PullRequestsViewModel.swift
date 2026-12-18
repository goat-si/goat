import Foundation
import Observation

@Observable
@MainActor
public final class PullRequestsViewModel {
    public let client: any GoatCoreClientProtocol

    public var stateFilter: PrStateFilterOption = .all
    public var watchedOnly: Bool = false
    public var searchQuery: String = ""
    public var selectedPrID: String?
    public var selectedMergeMethod: PrMergeMethod = .squash
    public var reviewFeedbackDraft: String = ""
    public var pendingConfirmation: PendingPrConfirmation?

    public private(set) var listState: PullRequestsLoadState = .idle
    public private(set) var detailState: PullRequestDetailLoadState = .idle
    public private(set) var isPerformingAction: Bool = false
    public private(set) var actionMessage: String?

    private var listGeneration: UInt64 = 0
    private var detailGeneration: UInt64 = 0

    public init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    public var snapshot: PrSnapshot? {
        if case .loaded(let snap) = listState { return snap }
        return nil
    }

    public var activeDetail: PrDetailItem? {
        if case .loaded(let detail) = detailState { return detail }
        return nil
    }

    public var currentFilter: PrFilter {
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        return PrFilter(
            state: stateFilter.prState,
            repo: nil,
            watchedOnly: watchedOnly,
            searchQuery: trimmed.isEmpty ? nil : trimmed
        )
    }

    /// Evaluates whether the active PR passes client-side mergeability & check safety guards.
    public func mergeGuardFailureReason(for detail: PrDetailItem) -> String? {
        let s = detail.summary
        if s.state != .open {
            return "PR #\(s.number) is \(s.state.rawValue.lowercased()) and cannot be merged."
        }
        if s.mergeable != .mergeable {
            return "Merge blocked: \(s.mergeable.label)."
        }
        if s.checkRollup.state == .failing {
            return "Merge blocked: \(s.checkRollup.failed) failing check(s)."
        }
        return nil
    }

    public func load(preserveActionMessage: Bool = false) async {
        listGeneration &+= 1
        let gen = listGeneration
        listState = .loading
        if !preserveActionMessage {
            actionMessage = nil
        }
        do {
            let next = try await client.loadPullRequests(filter: currentFilter)
            guard gen == listGeneration else { return }
            listState = .loaded(next)
        } catch {
            guard gen == listGeneration else { return }
            listState = .failed(error.localizedDescription)
        }
    }

    public func selectStateFilter(_ filter: PrStateFilterOption) async {
        stateFilter = filter
        await load()
    }

    public func toggleWatchedOnly() async {
        watchedOnly.toggle()
        await load()
    }

    public func updateSearchQuery(_ query: String) async {
        searchQuery = query
        await load()
    }

    public func resetFilters() async {
        stateFilter = .all
        watchedOnly = false
        searchQuery = ""
        await load()
    }

    public func openDetail(prID: String) async {
        detailGeneration &+= 1
        let gen = detailGeneration
        selectedPrID = prID
        detailState = .loading
        actionMessage = nil
        do {
            let detail = try await client.loadPullRequestDetail(prID: prID)
            guard gen == detailGeneration else { return }
            detailState = .loaded(detail)
        } catch {
            guard gen == detailGeneration else { return }
            detailState = .failed(error.localizedDescription)
        }
    }

    public func closeDetail() {
        selectedPrID = nil
        detailState = .idle
        pendingConfirmation = nil
        reviewFeedbackDraft = ""
    }

    public func toggleWatch(prID: String, currentlyWatched: Bool) async {
        actionMessage = nil
        do {
            let updated = try await client.setPullRequestWatched(prID: prID, watched: !currentlyWatched)
            actionMessage = updated.watched ? "Watching PR #\(updated.number)." : "Unwatched PR #\(updated.number)."
            await load(preserveActionMessage: true)
            if selectedPrID == prID {
                let detail = try await client.loadPullRequestDetail(prID: prID)
                detailState = .loaded(detail)
            }
        } catch {
            actionMessage = error.localizedDescription
        }
    }

    public func requestMergeConfirmation() {
        guard let detail = activeDetail else { return }
        if let blocked = mergeGuardFailureReason(for: detail) {
            actionMessage = blocked
            return
        }
        pendingConfirmation = .merge(
            prID: detail.summary.prID,
            number: detail.summary.number,
            headSHA: detail.summary.headSHA,
            method: selectedMergeMethod
        )
    }

    public func requestApproveConfirmation() {
        guard let detail = activeDetail else { return }
        pendingConfirmation = .approve(
            prID: detail.summary.prID,
            number: detail.summary.number,
            headSHA: detail.summary.headSHA
        )
    }

    public func requestChangesConfirmation() {
        guard let detail = activeDetail else { return }
        let trimmed = reviewFeedbackDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            actionMessage = "Enter review feedback before requesting changes."
            return
        }
        pendingConfirmation = .requestChanges(
            prID: detail.summary.prID,
            number: detail.summary.number,
            headSHA: detail.summary.headSHA,
            body: trimmed
        )
    }

    public func requestCloseOrReopenConfirmation() {
        guard let detail = activeDetail else { return }
        if detail.summary.state == .closed {
            pendingConfirmation = .reopen(
                prID: detail.summary.prID,
                number: detail.summary.number,
                headSHA: detail.summary.headSHA
            )
        } else if detail.summary.state == .open || detail.summary.state == .draft {
            pendingConfirmation = .close(
                prID: detail.summary.prID,
                number: detail.summary.number,
                headSHA: detail.summary.headSHA
            )
        }
    }

    public func cancelConfirmation() {
        pendingConfirmation = nil
    }

    public func confirmPendingAction() async {
        guard let pending = pendingConfirmation, !isPerformingAction else { return }
        pendingConfirmation = nil
        isPerformingAction = true
        actionMessage = nil
        defer { isPerformingAction = false }

        let prID: String
        let action: PrActionKind
        switch pending {
        case .merge(let id, _, let sha, let method):
            prID = id
            action = .merge(method: method, expectedHeadSHA: sha)
        case .approve(let id, _, let sha):
            prID = id
            action = .approve(expectedHeadSHA: sha)
        case .requestChanges(let id, _, let sha, let body):
            prID = id
            action = .requestChanges(body: body, expectedHeadSHA: sha)
        case .close(let id, _, let sha):
            prID = id
            action = .close(expectedHeadSHA: sha)
        case .reopen(let id, _, let sha):
            prID = id
            action = .reopen(expectedHeadSHA: sha)
        }

        do {
            let updated = try await client.performPullRequestAction(prID: prID, action: action)
            detailState = .loaded(updated)
            reviewFeedbackDraft = ""
            actionMessage = "Updated PR #\(updated.summary.number) (\(updated.summary.state.rawValue))."
            await load(preserveActionMessage: true)
        } catch {
            actionMessage = error.localizedDescription
        }
    }
}
