import Foundation
import Observation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The open sheet of one coordinator. The core orders and filters the threads and keeps the place of the pages. This model
/// holds the threads themselves, until the sheet closes.
@Observable
@MainActor
final class GroupSheetModel: Identifiable {
    private(set) var thread: ThreadSummary
    /// What the line above the list says. Threads that were all read here count as read until the host sends other numbers.
    private(set) var counts: LaunchedGroupCounts
    /// The groups that were added up for `counts`.
    private(set) var counted: [CountedGroup]
    private(set) var threads: [LaunchedThread] = []
    /// Lines of threads that started threads themselves.
    private(set) var nestedCounts: [String: LaunchedGroupCounts] = [:]
    private(set) var hasMore = true
    private(set) var isLoading = false
    private(set) var loadFailed = false
    /// Goes up with every page, also one that brought nothing for this filter. The end of the list asks again then.
    private(set) var pagesLoaded = 0
    private(set) var isMarkingRead = false
    var filter: FfiGroupFilter {
        didSet { if oldValue != filter { publish() } }
    }

    @ObservationIgnored private var client: (any LaunchedGroupsClient)?
    @ObservationIgnored private var sources: [LaunchedGroupSource]
    @ObservationIgnored private var handle = GroupSheetHandle()
    @ObservationIgnored private var held: [FfiSheetThreadKey: LaunchedThread] = [:]
    @ObservationIgnored private var liveKeys: Set<FfiSheetThreadKey> = []
    @ObservationIgnored private var isClosed = false
    @ObservationIgnored private var lastSync = 0
    /// Loads page after page. It belongs to the sheet, so a row that scrolls away does not stop it.
    @ObservationIgnored private var loader: Task<Void, Never>?
    /// The computer could be asked when the sheet looked last.
    @ObservationIgnored private var wasReachable = false
    /// As they came, with the unread threads.
    @ObservationIgnored private var reported: LaunchedGroupCounts
    @ObservationIgnored private var countsWhenRead: LaunchedGroupCounts?

    nonisolated let id: String

    init(thread: ThreadSummary, counts: LaunchedGroupCounts, client: (any LaunchedGroupsClient)?) {
        id = thread.id
        self.thread = thread
        self.counts = counts
        reported = counts
        counted = thread.childCounts.counted
        self.client = client
        sources = client?.launchedGroupSources(threadID: thread.id, machineID: thread.machineID) ?? []
        filter = Self.firstFilter(counts)
        wasReachable = isReachable
    }

    /// What the sheet opens on.
    static func firstFilter(_ counts: LaunchedGroupCounts) -> FfiGroupFilter {
        if counts.running > 0 || counts.needsYou > 0 { return .running }
        return counts.unread > 0 ? .unread : .all
    }

    // MARK: - Lists of the hosts

    private var isReachable: Bool { client?.canListThreads(machineID: thread.machineID) == true }

    /// True when the sheet has to load: a host has a list that it does not ask for, as after that host connected, or the
    /// computer is back after a load failed. The first one starts the sheet again. A list that is gone stays, so asking for the
    /// rest of it fails and nothing looks complete.
    func takeSources(of client: (any LaunchedGroupsClient)?) -> Bool {
        guard !isClosed, let client else { return false }
        self.client = client
        let isBack = isReachable && !wasReachable
        wasReachable = isReachable
        let now = client.launchedGroupSources(threadID: thread.id, machineID: thread.machineID)
        guard now.contains(where: { new in !sources.contains { $0.isSameList(as: new) } }) else {
            sources = sources.map { old in now.first { $0.isSameList(as: old) } ?? old }
            return isBack && loadFailed
        }
        sources = now
        startOver(keeping: [:])
        return true
    }

    private func startOver(keeping kept: [FfiSheetThreadKey: LaunchedThread]) {
        handle.dismiss()
        handle = GroupSheetHandle()
        loader?.cancel()
        loader = nil
        held = kept
        liveKeys.formIntersection(kept.keys)
        handle.upsert(threads: kept.values.map(\.core))
        publish()
    }

    // MARK: - Threads the phone holds anyway

    /// A number for the threads that are about to be collected. Collecting waits, so an older turn can end after a newer one.
    func beginSync() -> Int {
        lastSync += 1
        return lastSync
    }

    func isLatestSync(_ turn: Int) -> Bool { turn == lastSync && !isClosed }

    /// The threads of this coordinator in the live list, as they are now. `isInList` knows every thread of that list.
    func takeLive(
        _ children: [LaunchedThread], coordinator: ThreadSummary?, counts: LaunchedGroupCounts?, nested: [String: LaunchedGroupCounts],
        isInList: (String) -> Bool = { _ in false }
    ) {
        guard !isClosed else { return }
        let totalBefore = reported.total
        if let coordinator, coordinator != thread { thread = coordinator }
        if let counts {
            reported = counts
            if counts != countsWhenRead { countsWhenRead = nil }
            showCounts()
            if let coordinator, coordinator.childCounts.counted != counted { counted = coordinator.childCounts.counted }
        }
        if nested != nestedCounts { nestedCounts = nested }
        let keys = Set(children.map(Self.key))
        for gone in liveKeys.subtracting(keys) {
            // After a new connection a host that counts its groups sends finished threads no more. It still counts them.
            if !counted.isEmpty, reported.total >= totalBefore, held[gone]?.isQuiet == true, !isInList(gone.threadId) {
                held[gone]?.isListed = false
                continue
            }
            handle.remove(key: gone)
            held[gone] = nil
        }
        liveKeys = keys
        handle.upsert(threads: children.map(\.core))
        children.forEach(keep)
        publish()
        // The threads that were missing came with the list.
        if loadFailed, sources.isEmpty, hasEveryThread { startLoading() }
    }

    private func showCounts() {
        var shown = reported
        if countsWhenRead != nil { shown.unread = 0 }
        if shown != counts { counts = shown }
    }

    // MARK: - Pages

    /// How many threads of the filter the line above the list counts.
    private var wanted: Int {
        switch filter {
        case .running: counts.running + counts.needsYou
        case .unread: counts.unread
        case .all: counts.total
        }
    }

    /// What stands at the end of the list. It never looks complete while threads of the filter are missing and can be had.
    var end: LaunchedListEnd {
        guard threads.count < wanted || (filter == .all && hasMore) else { return .complete }
        if loadFailed { return .failed }
        if hasMore || isLoading { return .loads }
        // Every page is here, and none had what the line counts. The person can ask for them again.
        return threads.isEmpty ? .failed : .complete
    }

    /// The list goes on by itself until it has what the line counts. All threads load their first page.
    private var isIncomplete: Bool { hasMore && !loadFailed && threads.count < (filter == .all ? min(wanted, Self.firstPage) : wanted) }
    private static let firstPage = 25

    /// Loads the next page, and goes on while threads of the filter are missing. Waits for a load that runs already.
    func loadMore() async { await startLoading()?.value }

    /// For the row that came on screen.
    func loadMoreIfNeeded(after thread: LaunchedThread) async {
        guard end == .loads, threads.suffix(5).contains(where: { $0.id == thread.id }) else { return }
        await loadMore()
    }

    /// Asks again for what failed. When every page came and threads are still missing, it starts with the first page again.
    func retry() async {
        if !loadFailed, !hasMore { startOver(keeping: held) }
        await loadMore()
    }

    @discardableResult
    private func startLoading() -> Task<Void, Never>? {
        if let loader { return loader }
        guard !isClosed, let first = handle.beginLoad() else { return nil }
        let handle = handle
        let task = Task {
            var next: FfiSheetLoad? = first
            while let load = next {
                await self.load(load, into: handle)
                // The sheet started again and loads by itself, or it is closed.
                guard handle === self.handle, !isClosed else { return }
                pagesLoaded += 1
                show()
                next = isIncomplete ? handle.beginLoad() : nil
                show()
            }
            loader = nil
        }
        loader = task
        show()
        return task
    }

    /// Nothing is missing when the computer is there and counts no more threads than the phone holds.
    private var hasEveryThread: Bool { isReachable && reported.total <= held.count }

    private func load(_ load: FfiSheetLoad, into handle: GroupSheetHandle) async {
        let place = Place(load.cursor)
        guard let client, sources.indices.contains(place.source) else {
            // Nobody can be asked, as on the saved first screen, or while a computer that counts no groups is away.
            if hasEveryThread { _ = handle.finishLoad(token: load.token, threads: [], nextCursor: nil, remaining: 0) }
            else { _ = handle.failLoad(token: load.token) }
            return
        }
        do {
            let page = try await client.loadLaunchedGroupPage(sources[place.source], cursor: place.cursor)
            let isLastSource = place.source + 1 >= sources.count
            let next = page.nextCursor.map { Place(source: place.source, cursor: $0).text }
                ?? (isLastSource ? nil : Place(source: place.source + 1, cursor: nil).text)
            let later = sources.dropFirst(place.source + 1).reduce(0) { $0 + ($1.counts?.total ?? 0) }
            let isTaken = handle.finishLoad(
                token: load.token, threads: page.threads.map(\.core), nextCursor: next, remaining: UInt32(clamping: page.remaining + later)
            )
            if isTaken { page.threads.forEach(keep) }
        } catch {
            _ = handle.failLoad(token: load.token)
        }
    }

    /// The coordinator's threads can be on several machines, each with its own list. The sheet reads one list after the other,
    /// so the place of the next page names the list too.
    private struct Place {
        let source: Int
        let cursor: String?

        init(source: Int, cursor: String?) { (self.source, self.cursor) = (source, cursor) }

        init(_ text: String?) {
            let parts = text?.split(separator: " ", maxSplits: 1, omittingEmptySubsequences: false).map(String.init) ?? []
            source = parts.first.flatMap(Int.init) ?? 0
            cursor = parts.count > 1 && !parts[1].isEmpty ? parts[1] : nil
        }

        var text: String { "\(source) \(cursor ?? "")" }
    }

    // MARK: - Reading

    var canMarkAllRead: Bool { counts.unread > 0 && !isMarkingRead }

    /// The unread threads in the sheet, with what is on screen now.
    var unreadThreads: [LaunchedThread] { held.values.filter(\.isUnread) }

    func markingRead(_ isMarking: Bool) { isMarkingRead = isMarking }

    /// These were read. One with newer activity than at the tap stays unread. `whole` are the counts at the tap when every
    /// thread behind them was read.
    func noteRead(_ read: [LaunchedThread], whole: LaunchedGroupCounts? = nil) {
        for thread in read where held[Self.key(thread)]?.sequence == thread.sequence {
            handle.upsert(threads: [thread.asRead.core])
            keep(thread.asRead)
        }
        if let whole, whole == reported {
            countsWhenRead = whole
            showCounts()
        }
        publish()
    }

    // MARK: - State

    func close() {
        isClosed = true
        loader?.cancel()
        loader = nil
        handle.dismiss()
        held = [:]
        liveKeys = []
        show()
    }

    private static func key(_ thread: LaunchedThread) -> FfiSheetThreadKey {
        FfiSheetThreadKey(machineId: thread.thread.machineID, threadId: thread.id)
    }

    private func keep(_ thread: LaunchedThread) {
        let key = Self.key(thread)
        if let older = held[key], older.sequence > thread.sequence { return }
        held[key] = thread
    }

    /// Shows what the sheet holds now, and loads what is missing.
    private func publish() {
        show()
        if isIncomplete { startLoading() }
    }

    private func show() {
        let view = handle.view(filter: filter)
        let shown = view.threads.compactMap { held[$0] }
        if shown != threads { threads = shown }
        if hasMore != view.hasMore { hasMore = view.hasMore }
        if isLoading != view.isLoading { isLoading = view.isLoading }
        if loadFailed != view.loadFailed { loadFailed = view.loadFailed }
    }
}
