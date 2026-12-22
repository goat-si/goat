import Foundation

/// Materialized per-launcher child counts (PR #6838 `shell_launcher_counts` / `RustLauncherCardSummary`),
/// tracking non-archived direct/folded children under a launcher across machines.
public struct ThreadLauncherCountRollup: Sendable, Equatable, Hashable {
    public let totalCards: Int
    /// Exclusive of `needsYouCards` (matches `LaunchChildState` precedence: attention > working > finished).
    public let runningCards: Int
    public let needsYouCards: Int
    /// True for SQLite/host rollups (`shell_launcher_counts`) that include pinned/detached children under
    /// `launcher_key` (so unfolded pinned/detached rows must be subtracted). False for in-memory rollups
    /// computed from foldable candidate children (which already exclude pinned/detached rows).
    public let includesPinnedOrDetached: Bool

    public static let zero = ThreadLauncherCountRollup(totalCards: 0, runningCards: 0, needsYouCards: 0)

    public init(
        totalCards: Int,
        runningCards: Int = 0,
        needsYouCards: Int = 0,
        includesPinnedOrDetached: Bool = true
    ) {
        let clampedTotal = max(0, totalCards)
        let clampedAttention = min(clampedTotal, max(0, needsYouCards))
        let clampedRunning = min(max(0, clampedTotal - clampedAttention), max(0, runningCards))
        self.totalCards = clampedTotal
        self.runningCards = clampedRunning
        self.needsYouCards = clampedAttention
        self.includesPinnedOrDetached = includesPinnedOrDetached
    }
}

/// Host launch-page cursor & count state per launcher row (RN `launchPages.ts:15-56`, PR #6838 `launch_pages/2`
/// `crossMachineLaunchChildren`, PR #6404 OPT-19).
/// Note: Wave-3 Core/FFI wiring connects host `launch_pages/2` & `shell_launcher_counts` into
/// `ThreadsViewModel.setLaunchPages(_:)` / `setLauncherRollups(_:)` once `Sources/Core/**` FFI lands.
public struct ThreadLaunchPageTarget: Sendable, Equatable, Hashable {
    /// Monotonic pager instance / reconnect generation so auto-read re-arms cleanly on reconnect/reset.
    public let pagerGeneration: UInt64
    public let parentID: String
    /// Optional machine/environment ID owning `parentID` (used when dispatching remote `children` fetches).
    public let machineID: String?
    /// Opaque `before` cursor returned by the host's last `card_page` for this launcher (nil for page 1).
    public let beforeCursor: String?
    /// Remaining children held back by the host for this launcher.
    public let unsent: Int
    /// Authoritative host total for this launcher (`page.totalCount`), nil when legacy host omits it.
    public let hostTotal: Int?
    /// True when the host supports `launch_pages/2` cross-machine launcher rollups (`crossMachineLaunchChildren`).
    public let crossMachineLaunchChildren: Bool
    public let loading: Bool
    public let failed: Bool

    public init(
        pagerGeneration: UInt64 = 0,
        parentID: String,
        machineID: String? = nil,
        beforeCursor: String? = nil,
        unsent: Int,
        hostTotal: Int? = nil,
        crossMachineLaunchChildren: Bool = false,
        loading: Bool = false,
        failed: Bool = false
    ) {
        self.pagerGeneration = pagerGeneration
        self.parentID = parentID
        self.machineID = machineID
        self.beforeCursor = beforeCursor
        self.unsent = max(0, unsent)
        self.hostTotal = hostTotal.map { max(0, $0) }
        self.crossMachineLaunchChildren = crossMachineLaunchChildren
        self.loading = loading
        self.failed = failed
    }

    public func withStatus(loading: Bool, failed: Bool) -> ThreadLaunchPageTarget {
        ThreadLaunchPageTarget(
            pagerGeneration: pagerGeneration,
            parentID: parentID,
            machineID: machineID,
            beforeCursor: beforeCursor,
            unsent: unsent,
            hostTotal: hostTotal,
            crossMachineLaunchChildren: crossMachineLaunchChildren,
            loading: loading,
            failed: failed
        )
    }
}

/// Counts of children belonging to a launcher that unfolded into top-level rows (pinned, detached,
/// active under a snoozed launcher, or unsettled under a settled launcher) so rollups and `hostTotal`
/// never double-count them (RN `unfoldedSummary`, `threadListV2LaunchFold.ts:399-442`).
public struct ThreadLauncherUnfoldedSummary: Sendable, Equatable, Hashable {
    public var total: Int
    public var running: Int
    public var attention: Int

    public static let zero = ThreadLauncherUnfoldedSummary(total: 0, running: 0, attention: 0)

    public init(total: Int = 0, running: Int = 0, attention: Int = 0) {
        self.total = max(0, total)
        self.running = max(0, running)
        self.attention = max(0, attention)
    }
}

/// Result of resolving local loaded/SQLite counts against `launch_pages/2` or `launch_pages/1` host counts.
public struct ThreadResolvedLaunchCounts: Sendable, Equatable {
    public let localTotal: Int
    public let hostUnsent: Int
    public let totalCount: Int

    public init(localTotal: Int, hostUnsent: Int, totalCount: Int) {
        self.localTotal = localTotal
        self.hostUnsent = hostUnsent
        self.totalCount = totalCount
    }
}

/// 1:1 native port of RN `launchPages.ts` and `threadListV2LaunchFold.ts:resolveLauncherChildCounts`
/// (PR #6838 `223107afe1a` + PR #6404 `7d8fcd204cf`).
public enum ThreadLaunchPageResolver {
    /// Maximum quiet children kept for a collapsed launcher so dot previews stay exact without
    /// eagerly materializing 100–1,000 finished children into `listedThreads` or `ThreadListPartition`.
    public static let collapsedQuietPreviewCap = LaunchFoldConstants.maxDots

    /// Exact port of RN `resolveLauncherChildCounts` (`threadListV2LaunchFold.ts:355-393`).
    public static func resolveLauncherChildCounts(
        loadedCount: Int,
        sqliteTotal: Int,
        unsent: Int,
        hostTotal: Int? = nil,
        hostCrossMachine: Bool = false,
        unfoldedCount: Int = 0,
        sameMachineLoadedCount: Int = 0
    ) -> ThreadResolvedLaunchCounts {
        let localTotal = max(max(0, loadedCount), max(0, sqliteTotal))
        let clampedUnsent = max(0, unsent)
        let clampedUnfolded = max(0, unfoldedCount)
        let hostUnsent: Int
        if let hostTotal {
            let effectiveHostTotal = max(0, hostTotal - clampedUnfolded)
            if hostCrossMachine {
                hostUnsent = max(0, min(clampedUnsent, effectiveHostTotal - localTotal))
            } else {
                let sameMachineCached = min(
                    localTotal,
                    max(0, max(sameMachineLoadedCount, effectiveHostTotal - clampedUnsent))
                )
                hostUnsent = max(0, min(clampedUnsent, effectiveHostTotal - sameMachineCached))
            }
        } else {
            hostUnsent = clampedUnsent
        }
        return ThreadResolvedLaunchCounts(
            localTotal: localTotal,
            hostUnsent: hostUnsent,
            totalCount: localTotal + hostUnsent
        )
    }

    /// RN `resolveLauncherRollupLift` (`223107afe1a:threadListV2.ts:606-615`): lifts a quiet launcher into
    /// Priority when unloaded children in `shell_launcher_counts` still need attention or are running.
    public static func rollupLift(
        rollup: ThreadLauncherCountRollup?,
        unfoldedForRollup: ThreadLauncherUnfoldedSummary?
    ) -> LaunchLift? {
        guard let rollup else { return nil }
        let remainingAttention = max(0, rollup.needsYouCards - (unfoldedForRollup?.attention ?? 0))
        if remainingAttention > 0 { return .approval }
        let remainingRunning = max(0, rollup.runningCards - (unfoldedForRollup?.running ?? 0))
        if remainingRunning > 0 { return .working }
        return nil
    }

    /// Combines loaded child states with `shell_launcher_counts` rollup, unfolded exclusions,
    /// `launch_pages/2` metadata, and fallback host `ThreadChildCounts`.
    public static func summarize(
        loadedStates: [LaunchChildState],
        sameMachineLoadedCount: Int,
        rollup: ThreadLauncherCountRollup?,
        unfoldedAll: ThreadLauncherUnfoldedSummary?,
        unfoldedEscaped: ThreadLauncherUnfoldedSummary? = nil,
        launchPage: ThreadLaunchPageTarget?,
        hostCounts: ThreadChildCounts,
        subagentCount: Int = 0,
        subthreadCount: Int = 0
    ) -> (summary: LaunchGroupSummary, hasGroup: Bool, resolvedTotal: Int, resolvedUnsent: Int) {
        let hasRollupOrPage = rollup != nil || launchPage != nil
        if !hasRollupOrPage {
            let summary = summarizeLaunchGroup(
                loadedStates,
                hostCounts: hostCounts,
                subagentCount: subagentCount,
                subthreadCount: subthreadCount
            )
            // C-Gate P1-1: Host `children.total` includes archived subagents (card.rs:290-314).
            // Never fabricate an empty phantom fold row solely from archived-only counts.
            let hasActiveHostChildren = hostCounts.running > 0 || hostCounts.needsYou > 0
            let hasGroup = !loadedStates.isEmpty || hasActiveHostChildren
            return (summary, hasGroup, loadedStates.count, 0)
        }

        // Subtract pinned+detached+escaped from SQLite/host rollups (`includesPinnedOrDetached == true`),
        // and subtract ONLY escaped foldable children from in-memory candidate rollups (`includesPinnedOrDetached == false`)
        // so pinned/detached children are never double-subtracted (C-Gate R1 P1-1).
        let rollupUnfolded: ThreadLauncherUnfoldedSummary? = if let rollup {
            rollup.includesPinnedOrDetached ? unfoldedAll : (unfoldedEscaped ?? .zero)
        } else {
            unfoldedAll
        }
        let hostUnfoldedTotal = unfoldedAll?.total ?? 0
        let rollupUnfoldedTotal = rollupUnfolded?.total ?? 0
        let rollupUnfoldedRunning = rollupUnfolded?.running ?? 0
        let rollupUnfoldedAttention = rollupUnfolded?.attention ?? 0

        let sqliteTotal = max(0, (rollup?.totalCards ?? 0) - rollupUnfoldedTotal)
        let resolved = resolveLauncherChildCounts(
            loadedCount: loadedStates.count,
            sqliteTotal: sqliteTotal,
            unsent: launchPage?.unsent ?? 0,
            hostTotal: launchPage?.hostTotal,
            hostCrossMachine: launchPage?.crossMachineLaunchChildren ?? false,
            unfoldedCount: hostUnfoldedTotal,
            sameMachineLoadedCount: sameMachineLoadedCount
        )

        // C-Gate R1 P1-3 (RN `223107afe1a:threadListV2LaunchFold.ts:421-434`): once rollup/launchPage
        // resolution runs, never let raw un-subtracted `hostCounts` fabricate phantom groups when `totalCount == 0`
        // or stamp unfolded pinned/detached running/attention counts onto remaining folded rows.
        let totalCount = resolved.totalCount
        guard totalCount > 0 else {
            return (summarizeLaunchGroup([]), false, 0, 0)
        }

        let loadedAttention = loadedStates.filter { $0 == .attention }.count
        let loadedRunning = loadedStates.filter { $0 == .working }.count
        let rollupAttention = max(0, (rollup?.needsYouCards ?? 0) - rollupUnfoldedAttention)
        let rollupRunning = max(0, (rollup?.runningCards ?? 0) - rollupUnfoldedRunning)
        let attention = min(totalCount, max(loadedAttention, rollupAttention))
        let running = min(max(0, totalCount - attention), max(loadedRunning, rollupRunning))

        let dotCap = min(LaunchFoldConstants.maxDots, totalCount)
        var dots = Array(loadedStates.prefix(dotCap))
        if dots.count < dotCap {
            let extraAttention = max(0, attention - loadedAttention)
            let extraRunning = max(0, running - loadedRunning)
            let extraFinished = max(0, totalCount - dots.count - extraAttention - extraRunning)
            for _ in 0..<min(extraAttention, dotCap - dots.count) { dots.append(.attention) }
            for _ in 0..<min(extraRunning, dotCap - dots.count) { dots.append(.working) }
            for _ in 0..<min(extraFinished, dotCap - dots.count) { dots.append(.finished) }
        }

        var parts = ["\(totalCount) \(totalCount == 1 ? "thread" : "threads")"]
        if running > 0 { parts.append("\(running) running") }
        if attention > 0 { parts.append("\(attention) \(attention == 1 ? "needs" : "need") you") }
        let summary = LaunchGroupSummary(
            count: totalCount,
            running: running,
            attention: attention,
            states: loadedStates,
            text: parts.joined(separator: " · "),
            dots: dots,
            subagentCount: subagentCount,
            subthreadCount: subthreadCount
        )
        return (summary, true, totalCount, resolved.hostUnsent)
    }

    /// RN `opensWithLaunchRead` (`launchPages.ts:66-71`): opening/viewing an expanded group reads from the host
    /// only while fewer than one 25-row page is available locally (loaded or in SQLite/cache rollup).
    public static func opensWithLaunchRead(loaded: Int, sqliteTotal: Int? = nil) -> Bool {
        max(max(0, loaded), max(0, sqliteTotal ?? 0)) < LaunchFoldConstants.page
    }

    /// RN `expandedGroupsNeedingInitialRead` (`launchPages.ts:74-96`): already-expanded groups (saved preference
    /// or route-revealed) that still hold fewer than one 25-row page locally and have a ready host target.
    public static func expandedGroupsNeedingInitialRead(
        items: [ThreadListItem],
        targets: [String: ThreadLaunchPageTarget],
        rollups: [String: ThreadLauncherCountRollup] = [:],
        unfoldedCounts: [String: Int] = [:],
        unfoldedEscapedCounts: [String: Int] = [:]
    ) -> [ThreadLaunchPageTarget] {
        guard !items.isEmpty, !targets.isEmpty else { return [] }
        var pending: [ThreadLaunchPageTarget] = []
        for item in items {
            guard case .launchGroup(let group) = item, group.expanded else { continue }
            let sqliteTotal: Int? = rollups[group.parentID].map { rollup in
                let sub = rollup.includesPinnedOrDetached
                    ? (unfoldedCounts[group.parentID] ?? 0)
                    : (unfoldedEscapedCounts[group.parentID] ?? 0)
                return max(0, rollup.totalCards - max(0, sub))
            }
            guard opensWithLaunchRead(loaded: group.loadedCount, sqliteTotal: sqliteTotal),
                  let target = targets[group.parentID],
                  target.unsent > 0,
                  !target.loading,
                  !target.failed else {
                continue
            }
            pending.append(target)
        }
        return pending
    }
}

/// Tracks per-pager-instance single-shot initial auto-reads for saved/route-expanded launch groups
/// (OPT-19 `usePagedThreadList.ts:102-136` + Round 2 reconnect/reset re-arm without failure loops).
public struct ThreadLaunchGroupAutoReadTracker: Sendable, Equatable {
    private struct GroupState: Equatable, Sendable {
        var pagerGeneration: UInt64
        var failed: Bool
    }

    private var stateByGroup: [String: GroupState] = [:]

    public init() {}

    /// Marks a manually toggled group as collapsed (clearing its auto-read guard) or expanded (recording current pager).
    public mutating func noteToggle(parentID: String, willExpand: Bool, target: ThreadLaunchPageTarget?) {
        if !willExpand {
            stateByGroup.removeValue(forKey: parentID)
            return
        }
        if let target {
            stateByGroup[parentID] = GroupState(pagerGeneration: target.pagerGeneration, failed: target.failed)
        }
    }

    /// Computes which expanded launch groups should dispatch ONE initial child-page read right now.
    public mutating func nextReadsToDispatch(
        visible: Bool,
        items: [ThreadListItem],
        targets: [String: ThreadLaunchPageTarget],
        rollups: [String: ThreadLauncherCountRollup] = [:],
        unfoldedCounts: [String: Int] = [:],
        unfoldedEscapedCounts: [String: Int] = [:]
    ) -> [ThreadLaunchPageTarget] {
        var expandedKeys = Set<String>()
        for item in items {
            if case .launchGroup(let group) = item, group.expanded {
                expandedKeys.insert(group.parentID)
            }
        }
        for (groupKey, existing) in stateByGroup {
            guard expandedKeys.contains(groupKey), let target = targets[groupKey] else {
                stateByGroup.removeValue(forKey: groupKey)
                continue
            }
            if target.failed {
                stateByGroup[groupKey] = GroupState(pagerGeneration: existing.pagerGeneration, failed: true)
            } else if existing.failed {
                // Target reset after failure on the same pager instance: re-arm one fresh read.
                stateByGroup.removeValue(forKey: groupKey)
            }
        }

        guard visible else { return [] }
        let candidates = ThreadLaunchPageResolver.expandedGroupsNeedingInitialRead(
            items: items,
            targets: targets,
            rollups: rollups,
            unfoldedCounts: unfoldedCounts,
            unfoldedEscapedCounts: unfoldedEscapedCounts
        )
        var toDispatch: [ThreadLaunchPageTarget] = []
        for target in candidates {
            if let existing = stateByGroup[target.parentID],
               existing.pagerGeneration == target.pagerGeneration {
                continue
            }
            stateByGroup[target.parentID] = GroupState(pagerGeneration: target.pagerGeneration, failed: false)
            toDispatch.append(target)
        }
        return toDispatch
    }
}

extension ThreadsViewModel {
    public func setProjectRepositoryCatalog(_ catalog: ThreadProjectRepositoryCatalog) {
        guard loadedProjectRepositoryCatalog != catalog else { return }
        loadedProjectRepositoryCatalog = catalog
        groupedProjectRepositoryCatalog = catalog
        cachedProjectOptions = nil
    }

    public func setLaunchPages(_ pages: [String: ThreadLaunchPageTarget]) {
        guard launchPages != pages else { return }
        launchPages = pages
    }

    public func setLauncherRollups(_ rollups: [String: ThreadLauncherCountRollup]) {
        guard explicitLauncherRollups != rollups else { return }
        explicitLauncherRollups = rollups
    }

    /// Loads cross-machine `repositoryIdentity` project metadata from the in-memory host catalog (zero RPCs).
    public func loadProjectRepositoryCatalog(client: any GoatCoreClientProtocol) async {
        projectCatalogGeneration &+= 1
        let generation = projectCatalogGeneration
        do {
            let context = try await client.loadNewTaskContext()
            guard generation == projectCatalogGeneration else { return }
            let roots = (client as? any ThreadListRoutingClient)?.listFacts?.repositoryRoots() ?? [:]
            setProjectRepositoryCatalog(ThreadProjectRepositoryCatalog(projects: context.projects, repositoryRoots: roots))
        } catch {
            guard generation == projectCatalogGeneration else { return }
        }
    }

    /// Computes pending single-shot initial host child reads for visible saved/route-expanded launch groups (OPT-19).
    public func nextLaunchGroupInitialReads(visible: Bool, layout: ThreadListLayout) -> [ThreadLaunchPageTarget] {
        launchGroupAutoReadTracker.nextReadsToDispatch(
            visible: visible,
            items: layout.items,
            targets: launchPages,
            rollups: effectiveLauncherRollups,
            unfoldedCounts: layout.unfoldedCountsByParentID,
            unfoldedEscapedCounts: layout.unfoldedEscapedCountsByParentID
        )
    }

    nonisolated static func mergeLauncherRollups(
        computed: [String: ThreadLauncherCountRollup],
        explicit: [String: ThreadLauncherCountRollup]
    ) -> [String: ThreadLauncherCountRollup] {
        guard !explicit.isEmpty else { return computed }
        guard !computed.isEmpty else { return explicit }
        var merged = computed
        for (parentID, explicitRollup) in explicit {
            // Authoritative explicit SQLite/host rollup carries `includesPinnedOrDetached == true` and
            // spans unloaded rows; keep its semantics intact without mixing subtraction modes.
            merged[parentID] = explicitRollup
        }
        return merged
    }

    internal var effectiveLauncherRollups: [String: ThreadLauncherCountRollup] {
        Self.mergeLauncherRollups(computed: computedLauncherRollups, explicit: explicitLauncherRollups)
    }
}
