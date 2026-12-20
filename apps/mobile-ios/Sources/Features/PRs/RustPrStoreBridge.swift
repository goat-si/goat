import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Authoritative bridge over Rust `PrStoreHandle` (`crates/goat2-client-ffi/src/domains_mvp_ffi/prs.rs`).
/// Routes PR list caching, check rollup computation, head-SHA staleness checks, watch state, and
/// state/repo/query projection through Rust when `GoatClientCore` is linked; retains a minimal
/// pure-Swift fallback strictly under `#if !canImport(GoatClientCore)` for SwiftPM previews/tests.
public final class RustPrStoreBridge: @unchecked Sendable {
    private let lock = NSLock()
    #if canImport(GoatClientCore)
    private let handle = PrStoreHandle()
    private var trackedIDs: Set<String> = []
    private var observedSeq: UInt64 = 0
    #else
    private var records: [String: (entry: PullRequestListEntry, watched: Bool)] = [:]
    #endif

    public init() {}

    public var trackedCount: Int {
        lock.withLock {
            #if canImport(GoatClientCore)
            return (try? Int(handle.snapshot().totalCount)) ?? trackedIDs.count
            #else
            return records.count
            #endif
        }
    }

    public var watchedCount: Int {
        lock.withLock {
            #if canImport(GoatClientCore)
            return (try? Int(handle.snapshot().watchedCount)) ?? 0
            #else
            return records.values.filter(\.watched).count
            #endif
        }
    }

    public func syncEntries(_ entries: [PullRequestListEntry], replacingAll: Bool) {
        lock.withLock {
            let incomingIDs = Set(entries.map(\.id))
            #if canImport(GoatClientCore)
            if replacingAll {
                for staleID in trackedIDs where !incomingIDs.contains(staleID) { _ = try? handle.removePr(prId: staleID) }
                trackedIDs = incomingIDs
            } else {
                trackedIDs.formUnion(incomingIDs)
            }
            for entry in entries {
                observedSeq &+= 1
                _ = try? handle.upsertPr(input: Self.makeDetailInput(entry: entry, body: "", checks: [], observedSeq: observedSeq))
            }
            #else
            if replacingAll { records = records.filter { incomingIDs.contains($0.key) } }
            for entry in entries { records[entry.id] = (entry, records[entry.id]?.watched ?? false) }
            #endif
        }
    }

    public func upsertDetail(_ detail: PullRequestDetailRecord) {
        lock.withLock {
            #if canImport(GoatClientCore)
            observedSeq &+= 1
            trackedIDs.insert(detail.entry.id)
            _ = try? handle.upsertPr(input: Self.makeDetailInput(entry: detail.entry, body: detail.body, checks: detail.checks, observedSeq: observedSeq))
            #else
            records[detail.entry.id] = (detail.entry, records[detail.entry.id]?.watched ?? false)
            #endif
        }
    }

    /// Replaces CI checks for `prID` strictly when `expectedHeadSha` matches the stored head SHA,
    /// returning the authoritative Rust check rollup state (or `nil` on mismatch / missing PR).
    @discardableResult
    public func upsertChecks(prID: String, expectedHeadSha: String, checks: [PrCheckRunItem]) -> PrCheckRollupState? {
        guard !expectedHeadSha.isEmpty else { return nil }
        return lock.withLock {
            #if canImport(GoatClientCore)
            guard let rollup = try? handle.upsertChecks(prId: prID, expectedHeadSha: expectedHeadSha, checks: checks.map(Self.toFfiCheckRun)) else {
                return nil
            }
            return Self.fromFfiRollupState(rollup.state)
            #else
            guard var rec = records[prID], rec.entry.headSha == expectedHeadSha else { return nil }
            let state = Self.computeFallbackRollupState(checks)
            rec.entry = rec.entry.updating(checksState: state)
            records[prID] = rec
            return state
            #endif
        }
    }

    @discardableResult
    public func setWatched(prID: String, watched: Bool) -> Bool {
        lock.withLock {
            #if canImport(GoatClientCore)
            return (try? handle.setWatched(prId: prID, watched: watched)) ?? false
            #else
            guard var rec = records[prID] else { return false }
            rec.watched = watched; records[prID] = rec
            return watched
            #endif
        }
    }

    public func setMergeableState(prID: String, expectedHeadSha: String, mergeable: PrMergeableState) {
        guard !expectedHeadSha.isEmpty else { return }
        lock.withLock {
            #if canImport(GoatClientCore)
            try? handle.setMergeableState(prId: prID, expectedHeadSha: expectedHeadSha, mergeable: Self.toFfiMergeable(mergeable))
            #else
            _ = (prID, expectedHeadSha, mergeable)
            #endif
        }
    }

    /// Projects & filters PR entries through `PrStoreHandle.setFilter` + UI facet filters.
    public func filterEntries(
        _ entries: [PullRequestListEntry],
        controls: PullRequestListControls,
        query: String,
        environmentId: String?
    ) -> [PullRequestListEntry] {
        #if canImport(GoatClientCore)
        let parsed = PullRequestFilterRules.parseQuery(query)
        let effectiveDraft = parsed.draft ?? controls.filters.draft
        let ffiState: FfiPrState? = switch controls.state {
        case .closed: .closed
        case .merged: .merged
        case .open: effectiveDraft == .only ? .draft : (effectiveDraft == .hide ? .open : nil)
        case .all: effectiveDraft == .only ? .draft : nil
        }
        let freeWords = parsed.freeText.split(whereSeparator: \.isWhitespace).map(String.init)
        let ffiQuery: String? = {
            guard freeWords.count == 1, let token = freeWords.first else { return nil }
            let lower = token.lowercased()
            let hitsUIOnly = entries.contains {
                $0.baseBranch.lowercased().contains(lower) || $0.labels.contains { $0.name.lowercased().contains(lower) }
            }
            return hitsUIOnly ? nil : token
        }()
        let filter = FfiPrFilter(state: ffiState, repo: nil, watchedOnly: false, searchQuery: ffiQuery)
        let entryByID = Dictionary(entries.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let rustOrderedIDs: [String]? = lock.withLock {
            if trackedIDs != Set(entryByID.keys) {
                for staleID in trackedIDs where entryByID[staleID] == nil { _ = try? handle.removePr(prId: staleID) }
                for entry in entryByID.values where !trackedIDs.contains(entry.id) {
                    observedSeq &+= 1
                    _ = try? handle.upsertPr(input: Self.makeDetailInput(entry: entry, body: "", checks: [], observedSeq: observedSeq))
                }
                trackedIDs = Set(entryByID.keys)
            }
            return try? handle.setFilter(filter: filter).map(\.prId)
        }
        if let rustOrderedIDs {
            return PullRequestFilterRules.filterList(
                rustOrderedIDs.compactMap { entryByID[$0] },
                controls: controls, query: query, environmentId: environmentId
            )
        }
        #endif
        return PullRequestFilterRules.filterList(entries, controls: controls, query: query, environmentId: environmentId)
    }

    public static func entryWithChecksState(_ item: PullRequestListEntry, checksState: PrCheckRollupState) -> PullRequestListEntry {
        item.updating(checksState: checksState)
    }

    #if canImport(GoatClientCore)
    private static func makeDetailInput(entry: PullRequestListEntry, body: String, checks: [PrCheckRunItem], observedSeq: UInt64) -> FfiPrDetailInput {
        FfiPrDetailInput(
            prId: entry.id, repo: entry.repository.isEmpty ? "unknown" : entry.repository,
            number: UInt64(max(0, entry.number)), title: entry.title, body: body,
            author: entry.author?.login ?? "", url: entry.url.isEmpty ? nil : entry.url,
            state: toFfiState(entry.state, isDraft: entry.isDraft), mergeable: toFfiMergeable(entry.mergeability),
            headRef: entry.headBranch, baseRef: entry.baseBranch, headSha: entry.headSha.isEmpty ? "unknown" : entry.headSha,
            observedSeq: observedSeq, watched: nil, checks: checks.map(toFfiCheckRun),
            reviewComments: [], updatedAtMs: entry.updatedAtMs
        )
    }

    private static func toFfiState(_ state: PrState, isDraft: Bool) -> FfiPrState {
        switch state {
        case .open: return isDraft ? .draft : .open
        case .draft: return .draft
        case .merged: return .merged
        case .closed: return .closed
        }
    }

    private static func toFfiMergeable(_ state: PrMergeableState) -> FfiPrMergeableState {
        switch state {
        case .mergeable: return .mergeable
        case .conflicting: return .conflicting
        case .behind: return .behind
        case .blocked: return .blocked
        case .unknown: return .unknown
        }
    }

    private static func toFfiCheckRun(_ item: PrCheckRunItem) -> FfiPrCheckRun {
        let status: FfiPrCheckStatus = switch item.status {
        case .queued: .queued; case .inProgress: .inProgress; case .completed: .completed
        }
        let conclusion: FfiPrCheckConclusion = switch item.conclusion {
        case .success: .success; case .failure: .failure; case .neutral: .neutral; case .cancelled: .cancelled
        case .timedOut: .timedOut; case .skipped: .skipped; case .actionRequired: .actionRequired; case .pending: .pending
        }
        return FfiPrCheckRun(checkId: item.checkID, name: item.name, status: status, conclusion: conclusion, detailsUrl: item.detailsURL, updatedAtMs: item.updatedAtMs)
    }

    private static func fromFfiRollupState(_ state: FfiPrCheckRollupState) -> PrCheckRollupState {
        switch state {
        case .empty: return .empty; case .passing: return .passing; case .pending: return .pending
        case .failing: return .failing; case .cancelled: return .cancelled
        }
    }
    #else
    private static func computeFallbackRollupState(_ checks: [PrCheckRunItem]) -> PrCheckRollupState {
        guard !checks.isEmpty else { return .empty }
        var hasPending = false, hasCancelled = false
        for check in checks {
            if check.status != .completed { hasPending = true; continue }
            switch check.conclusion {
            case .failure, .timedOut, .actionRequired: return .failing
            case .pending: hasPending = true
            case .cancelled: hasCancelled = true
            case .success, .skipped, .neutral: break
            }
        }
        return hasPending ? .pending : (hasCancelled ? .cancelled : .passing)
    }
    #endif
}
