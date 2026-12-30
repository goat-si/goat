import Foundation

/// Materialized per-launcher child counts (PR #6838 `shell_launcher_counts` / `RustLauncherCardSummary`),
/// tracking non-archived direct/folded children under a launcher across machines.
public struct ThreadLauncherCountRollup: Sendable, Equatable, Hashable {
    public let totalCards: Int
    /// Exclusive of `needsYouCards` (a thread that needs the person counts only there).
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
/// The client fills it from the `card_page` of the first answer (`LaunchedGroupsClient.launchPageTargets`).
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

    public init(
        pagerGeneration: UInt64 = 0,
        parentID: String,
        machineID: String? = nil,
        beforeCursor: String? = nil,
        unsent: Int,
        hostTotal: Int? = nil,
        crossMachineLaunchChildren: Bool = false
    ) {
        self.pagerGeneration = pagerGeneration
        self.parentID = parentID
        self.machineID = machineID
        self.beforeCursor = beforeCursor
        self.unsent = max(0, unsent)
        self.hostTotal = hostTotal.map { max(0, $0) }
        self.crossMachineLaunchChildren = crossMachineLaunchChildren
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
