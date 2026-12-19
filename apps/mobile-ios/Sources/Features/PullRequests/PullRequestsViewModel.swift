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
    public private(set) var actionMessageTone: PrActionMessageTone = .neutral
    public private(set) var actionMessagePrID: String?
    public private(set) var lastExecutedSearchQuery: String = ""
    public private(set) var lastKnownWatchedCount: Int?

    private var listGeneration: UInt64 = 0
    private var detailGeneration: UInt64 = 0
    private var lastLoadedSnapshot: PrSnapshot?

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

    /// Feedback message scoped to the currently open PR detail sheet so a late action on another PR never leaks across sheets.
    public var detailActionMessage: String? {
        guard let message = actionMessage else { return nil }
        if let ownerID = actionMessagePrID, ownerID != selectedPrID {
            return nil
        }
        return message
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
        let querySnapshot = searchQuery
        let previousState = listState
        listState = .loading
        if !preserveActionMessage {
            setActionMessage(nil, tone: .neutral)
        }
        do {
            let next = try await client.loadPullRequests(filter: currentFilter)
            if Task.isCancelled {
                if gen == listGeneration {
                    listState = lastLoadedSnapshot.map(PullRequestsLoadState.loaded) ?? .idle
                }
                return
            }
            guard gen == listGeneration else { return }
            lastExecutedSearchQuery = querySnapshot
            lastLoadedSnapshot = next
            lastKnownWatchedCount = next.watchedCount
            listState = .loaded(next)
        } catch is CancellationError {
            if gen == listGeneration {
                listState = lastLoadedSnapshot.map(PullRequestsLoadState.loaded) ?? previousState
                if case .loading = listState {
                    listState = .idle
                }
            }
        } catch {
            if Task.isCancelled {
                if gen == listGeneration {
                    listState = lastLoadedSnapshot.map(PullRequestsLoadState.loaded) ?? .idle
                }
                return
            }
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
        setActionMessage(nil, tone: .neutral)
        do {
            let detail = try await client.loadPullRequestDetail(prID: prID)
            guard gen == detailGeneration, selectedPrID == prID else { return }
            detailState = .loaded(detail)
        } catch {
            guard gen == detailGeneration, selectedPrID == prID else { return }
            detailState = .failed(error.localizedDescription)
        }
    }

    public func closeDetail() {
        detailGeneration &+= 1
        selectedPrID = nil
        detailState = .idle
        pendingConfirmation = nil
        reviewFeedbackDraft = ""
    }

    public func toggleWatch(prID: String, currentlyWatched: Bool) async {
        let detailGen = detailGeneration
        setActionMessage(nil, tone: .neutral)
        do {
            let updated = try await client.setPullRequestWatched(prID: prID, watched: !currentlyWatched)
            setActionMessage(
                updated.watched ? "Watching PR #\(updated.number)." : "Unwatched PR #\(updated.number).",
                tone: .success,
                prID: prID
            )
            await load(preserveActionMessage: true)
            if selectedPrID == prID, detailGen == detailGeneration {
                let detail = try await client.loadPullRequestDetail(prID: prID)
                guard detailGen == detailGeneration, selectedPrID == prID else { return }
                detailState = .loaded(detail)
            }
        } catch {
            setActionMessage(error.localizedDescription, tone: .error, prID: prID)
        }
    }

    public func requestMergeConfirmation() {
        guard let detail = activeDetail else { return }
        if let blocked = mergeGuardFailureReason(for: detail) {
            setActionMessage(blocked, tone: .warning, prID: detail.summary.prID)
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
            setActionMessage("Enter review feedback before requesting changes.", tone: .warning, prID: detail.summary.prID)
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
        let detailGen = detailGeneration
        setActionMessage(nil, tone: .neutral)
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
            if detailGen == detailGeneration, selectedPrID == prID {
                detailState = .loaded(updated)
                reviewFeedbackDraft = ""
            }
            setActionMessage(
                "Updated PR #\(updated.summary.number) (\(updated.summary.state.rawValue)).",
                tone: .success,
                prID: prID
            )
            await load(preserveActionMessage: true)
        } catch {
            setActionMessage(error.localizedDescription, tone: .error, prID: prID)
        }
    }

    private func setActionMessage(_ message: String?, tone: PrActionMessageTone, prID: String? = nil) {
        actionMessage = message
        actionMessageTone = message == nil ? .neutral : tone
        actionMessagePrID = message == nil ? nil : prID
    }
}
