import Foundation

/// Spaces the Threads list's fleet-wide work while only live data changes.
///
/// One projection reads every thread of every machine, and a busy fleet changes several times a second. A filter, a
/// search or a fold the person touched projects at once. Live changes share one pass per interval, the pass in
/// flight always reaches the screen, and the interval grows on a slow phone so the list stays a small share of a core.
@MainActor
final class ThreadsProjectionPacer {
    typealias Request = ThreadsListBackgroundProjector.Request

    static let minInterval: Duration = .seconds(1)
    static let maxInterval: Duration = .seconds(3)
    /// Rest at least this many times as long as the last pass took.
    static let restPerWork = 8
    /// The host's answer to something the person just asked for is shown without waiting for the interval.
    static let interactionGrace: Duration = .seconds(3)
    /// The host page only adds rows the live cards lack, so live changes ask for it less often than they redraw.
    static let pageReloadInterval: Duration = .seconds(3)

    /// The newest request nobody projected yet.
    var queued: Request?
    /// The thread list last compared for a page reload; `threads` is nil when none was loaded.
    struct PageReloadBaseline {
        let threads: [ThreadSummary]?
    }

    var pageReloadBaseline: PageReloadBaseline?

    private var lastStartedAt: ContinuousClock.Instant?
    private var lastDuration: Duration = .zero
    private var lastInteractionAt: ContinuousClock.Instant?
    private var lastPageReloadAt: ContinuousClock.Instant?

    nonisolated init() {}

    func noteInteraction() { lastInteractionAt = .now }

    func answersRecentInteraction(_ key: ThreadsBackgroundProjectionKey, after previous: ThreadsBackgroundProjectionKey) -> Bool {
        guard key.pagerThreadsRevision != previous.pagerThreadsRevision, let lastInteractionAt else { return false }
        return ContinuousClock.now - lastInteractionAt < Self.interactionGrace
    }

    func projectionStarted() { lastStartedAt = .now }

    func projectionFinished() {
        if let lastStartedAt { lastDuration = .now - lastStartedAt }
    }

    static func interval(afterPassOf duration: Duration) -> Duration {
        min(maxInterval, max(minInterval, duration * restPerWork))
    }

    func remainingRest() -> Duration {
        guard let lastStartedAt else { return .zero }
        return max(.zero, Self.interval(afterPassOf: lastDuration) - (.now - lastStartedAt))
    }

    func pageReloaded() { lastPageReloadAt = .now }

    func remainingPageReloadRest() -> Duration {
        guard let lastPageReloadAt else { return .zero }
        return max(.zero, Self.pageReloadInterval - (.now - lastPageReloadAt))
    }
}

extension ThreadsBackgroundProjectionKey {
    /// True when nothing the person controls differs, only what the machines sent.
    func differsOnlyInLiveData(from other: Self) -> Bool {
        pagerScope == other.pagerScope
            && isSearchPresented == other.isSearchPresented
            && searchQuery == other.searchQuery
            && selectedMachineID == other.selectedMachineID
            && selectedProjectName == other.selectedProjectName
            && showsTerminals == other.showsTerminals
            && selectedThreadID == other.selectedThreadID
            && shelves == other.shelves
            && priorityHolds == other.priorityHolds
            && hidesGoatBotThreads == other.hidesGoatBotThreads
            && pageLimit == other.pageLimit
            && expandedLaunchGroups == other.expandedLaunchGroups
            && launchGroupLimits == other.launchGroupLimits
            && routeCollapsed == other.routeCollapsed
            && fetchedLaunchChildrenRevision == other.fetchedLaunchChildrenRevision
            && loadingLaunchGroupParentIDs == other.loadingLaunchGroupParentIDs
            && failedLaunchGroupParentIDs == other.failedLaunchGroupParentIDs
            && clockTick == other.clockTick
    }
}
