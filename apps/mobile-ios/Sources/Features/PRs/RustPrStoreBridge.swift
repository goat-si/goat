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
    private struct EntryFingerprint: Equatable {
        let title: String, repo: String, state: PrState, isDraft: Bool, headBranch: String, headSha: String, author: String?, updatedAtMs: UInt64
        init(_ e: PullRequestListEntry) {
            title = e.title; repo = e.repository; state = e.state; isDraft = e.isDraft
            headBranch = e.headBranch; headSha = e.headSha; author = e.author?.login; updatedAtMs = e.updatedAtMs
        }
    }
    private let handle = PrStoreHandle()
    private var fingerprintsByID: [String: EntryFingerprint] = [:]
    private var cachedDetailByID: [String: (body: String, checks: [PrCheckRunItem])] = [:]
    private var observedSeq: UInt64 = 0
    #else
    private var records: [String: (entry: PullRequestListEntry, watched: Bool)] = [:]
    #endif

    public init() {}

    public var trackedCount: Int {
        lock.withLock {
            #if canImport(GoatClientCore)
            return (try? Int(handle.snapshot().totalCount)) ?? fingerprintsByID.count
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
                for staleID in Array(fingerprintsByID.keys) where !incomingIDs.contains(staleID) {
                    _ = try? handle.removePr(prId: staleID)
                    fingerprintsByID.removeValue(forKey: staleID)
                    cachedDetailByID.removeValue(forKey: staleID)
                }
            }
            for entry in entries { _ = upsertEntryLocked(entry) }
            #else
            if replacingAll { records = records.filter { incomingIDs.contains($0.key) } }
            for entry in entries { records[entry.id] = (entry, records[entry.id]?.watched ?? false) }
            #endif
        }
    }

    public func upsertDetail(_ detail: PullRequestDetailRecord) {
        lock.withLock {
            #if canImport(GoatClientCore)
            cachedDetailByID[detail.entry.id] = (detail.body, detail.checks)
            observedSeq &+= 1
            let input = Self.makeDetailInput(entry: detail.entry, body: detail.body, checks: detail.checks, observedSeq: observedSeq)
            if (try? handle.upsertPr(input: input)) != nil {
                fingerprintsByID[detail.entry.id] = EntryFingerprint(detail.entry)
            }
            #else
            records[detail.entry.id] = (detail.entry, records[detail.entry.id]?.watched ?? false)
            #endif
        }
    }

    /// Replaces CI checks for `prID` strictly when `expectedHeadSha` matches the stored head SHA,
    /// returning the authoritative Rust check rollup state (or `nil` on mismatch / missing PR).
    @discardableResult
    public func upsertChecks(prID: String, expectedHeadSha: String, checks: [PrCheckRunItem]) -> PrCheckRollupState? {
        let trimmedSha = expectedHeadSha.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSha.isEmpty else { return nil }
        return lock.withLock {
            #if canImport(GoatClientCore)
            guard let rollup = try? handle.upsertChecks(prId: prID, expectedHeadSha: trimmedSha, checks: checks.map(Self.toFfiCheckRun)) else {
                return nil
            }
            if var cached = cachedDetailByID[prID] { cached.checks = checks; cachedDetailByID[prID] = cached }
            return Self.fromFfiRollupState(rollup.state)
            #else
            guard var rec = records[prID], rec.entry.headSha.trimmingCharacters(in: .whitespacesAndNewlines) == trimmedSha else { return nil }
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
        let trimmedSha = expectedHeadSha.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSha.isEmpty else { return }
        lock.withLock {
            #if canImport(GoatClientCore)
            try? handle.setMergeableState(prId: prID, expectedHeadSha: trimmedSha, mergeable: Self.toFfiMergeable(mergeable))
            #else
            _ = (prID, trimmedSha, mergeable)
            #endif
        }
    }

    /// Runs `syncEntries` strictly off MainActor so `PrStoreHandle` FFI + lock acquisition never stalls UI frames (`P1-6`).
    public func syncEntriesOffMainActor(_ entries: [PullRequestListEntry], replacingAll: Bool) async {
        let worker = Task.detached(priority: .userInitiated) {
            self.syncEntries(entries, replacingAll: replacingAll)
        }
        await withTaskCancellationHandler {
            await worker.value
        } onCancel: {
            worker.cancel()
        }
    }

    /// Projects & filters PR entries through `PrStoreHandle.setFilter` strictly off MainActor (`P1-6`).
    public func filterEntriesOffMainActor(
        _ entries: [PullRequestListEntry],
        controls: PullRequestListControls,
        query: String,
        environmentId: String?
    ) async -> [PullRequestListEntry] {
        let worker = Task.detached(priority: .userInitiated) {
            self.filterEntries(entries, controls: controls, query: query, environmentId: environmentId)
        }
        return await withTaskCancellationHandler {
            await worker.value
        } onCancel: {
            worker.cancel()
        }
    }

    /// Atomically syncs entries into `PrStoreHandle` and computes the filtered projection strictly off MainActor (`P1-6`).
    public func syncAndFilterOffMainActor(
        _ entries: [PullRequestListEntry],
        replacingAll: Bool,
        controls: PullRequestListControls,
        query: String,
        environmentId: String?
    ) async -> [PullRequestListEntry] {
        let worker = Task.detached(priority: .userInitiated) {
            self.syncEntries(entries, replacingAll: replacingAll)
            return self.filterEntries(entries, controls: controls, query: query, environmentId: environmentId)
        }
        return await withTaskCancellationHandler {
            await worker.value
        } onCancel: {
            worker.cancel()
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
        // Avoid `.draft` when `controls.state == .all` so closed drafts are not excluded by Rust.
        let ffiState: FfiPrState? = switch controls.state {
        case .closed: .closed
        case .merged: .merged
        case .open: effectiveDraft == .only ? .draft : (effectiveDraft == .hide ? .open : nil)
        case .all: nil
        }
        // Only delegate ASCII single-token free text to Rust (`PrStore` uses `to_ascii_lowercase`).
        let freeWords = parsed.freeText.split(whereSeparator: \.isWhitespace).map(String.init)
        let ffiQuery: String? = {
            guard freeWords.count == 1, let token = freeWords.first, token.allSatisfy(\.isASCII) else { return nil }
            let lower = token.lowercased()
            let hitsUIOnly = entries.contains {
                $0.baseBranch.lowercased().contains(lower) || $0.labels.contains { $0.name.lowercased().contains(lower) }
            }
            return hitsUIOnly ? nil : token
        }()
        let filter = FfiPrFilter(state: ffiState, repo: nil, watchedOnly: false, searchQuery: ffiQuery)
        let entryByID = Dictionary(entries.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let rustOrderedIDs: [String]? = lock.withLock {
            for staleID in Array(fingerprintsByID.keys) where entryByID[staleID] == nil {
                _ = try? handle.removePr(prId: staleID)
                fingerprintsByID.removeValue(forKey: staleID)
                cachedDetailByID.removeValue(forKey: staleID)
            }
            var allSynced = true
            for entry in entryByID.values {
                if fingerprintsByID[entry.id] != EntryFingerprint(entry) {
                    if !upsertEntryLocked(entry) { allSynced = false }
                }
            }
            guard allSynced else { return nil }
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
    private func upsertEntryLocked(_ entry: PullRequestListEntry) -> Bool {
        let safeID = entry.id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !safeID.isEmpty else { return false }
        observedSeq &+= 1
        let cached = cachedDetailByID[entry.id]
        let input = Self.makeDetailInput(
            entry: entry,
            body: cached?.body ?? "",
            checks: cached?.checks ?? [],
            observedSeq: observedSeq
        )
        guard (try? handle.upsertPr(input: input)) != nil else { return false }
        fingerprintsByID[entry.id] = EntryFingerprint(entry)
        return true
    }

    private static func makeDetailInput(entry: PullRequestListEntry, body: String, checks: [PrCheckRunItem], observedSeq: UInt64) -> FfiPrDetailInput {
        let trimmedRepo = entry.repository.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedSha = entry.headSha.trimmingCharacters(in: .whitespacesAndNewlines)
        return FfiPrDetailInput(
            prId: entry.id, repo: trimmedRepo.isEmpty ? "unknown" : trimmedRepo,
            number: UInt64(max(0, entry.number)), title: entry.title, body: body,
            author: entry.author?.login ?? "", url: entry.url.isEmpty ? nil : entry.url,
            state: toFfiState(entry.state, isDraft: entry.isDraft), mergeable: toFfiMergeable(entry.mergeability),
            headRef: entry.headBranch, baseRef: entry.baseBranch, headSha: trimmedSha.isEmpty ? "unknown" : trimmedSha,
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
        case .mergeable: return .mergeable; case .conflicting: return .conflicting
        case .behind: return .behind; case .blocked: return .blocked; case .unknown: return .unknown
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
