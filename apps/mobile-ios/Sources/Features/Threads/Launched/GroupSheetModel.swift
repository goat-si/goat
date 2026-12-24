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
    private(set) var counts: LaunchedGroupCounts
    /// The groups that were added up for `counts`.
    private(set) var counted: [CountedGroup]
    private(set) var threads: [LaunchedThread] = []
    /// Lines of threads that started threads themselves.
    private(set) var nestedCounts: [String: LaunchedGroupCounts] = [:]
    private(set) var hasMore = true
    private(set) var isLoading = false
    private(set) var loadFailed = false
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

    nonisolated let id: String

    init(thread: ThreadSummary, counts: LaunchedGroupCounts, client: (any LaunchedGroupsClient)?) {
        id = thread.id
        self.thread = thread
        self.counts = counts
        counted = thread.childCounts.counted
        self.client = client
        sources = client?.launchedGroupSources(threadID: thread.id, machineID: thread.machineID) ?? []
        filter = Self.firstFilter(counts)
    }

    /// What the sheet opens on.
    static func firstFilter(_ counts: LaunchedGroupCounts) -> FfiGroupFilter {
        if counts.running > 0 || counts.needsYou > 0 { return .running }
        return counts.unread > 0 ? .unread : .all
    }

    // MARK: - Lists of the hosts

    /// Starts the sheet again when a host has a list that it does not ask for, as after that host connected. True when it did.
    /// A list that is gone stays, so asking for the rest of it fails and nothing looks complete.
    func takeSources(of client: (any LaunchedGroupsClient)?) -> Bool {
        guard !isClosed, let client else { return false }
        self.client = client
        let now = client.launchedGroupSources(threadID: thread.id, machineID: thread.machineID)
        guard now.contains(where: { new in !sources.contains { $0.isSameList(as: new) } }) else {
            sources = sources.map { old in now.first { $0.isSameList(as: old) } ?? old }
            return false
        }
        sources = now
        handle.dismiss()
        handle = GroupSheetHandle()
        held = [:]
        liveKeys = []
        publish()
        return true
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
        let totalBefore = self.counts.total
        if let coordinator, coordinator != thread { thread = coordinator }
        if let counts {
            if counts != self.counts { self.counts = counts }
            if let coordinator, coordinator.childCounts.counted != counted { counted = coordinator.childCounts.counted }
        }
        if nested != nestedCounts { nestedCounts = nested }
        let keys = Set(children.map(Self.key))
        for gone in liveKeys.subtracting(keys) {
            // After a new connection a host that counts its groups sends finished threads no more. It still counts them.
            if !counted.isEmpty, self.counts.total >= totalBefore, held[gone]?.isQuiet == true, !isInList(gone.threadId) {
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
    }

    // MARK: - Pages

    /// The filter has fewer threads than the line counts, so a further page can add some.
    var isShort: Bool {
        switch filter {
        case .running: threads.count < counts.running + counts.needsYou
        case .unread: threads.count < counts.unread
        case .all: hasMore
        }
    }

    /// Loads the next page. Unread goes on until it has as many threads as the line counts.
    func loadMore() async {
        let handle = handle
        repeat {
            guard let load = handle.beginLoad() else { return }
            publish()
            await self.load(load, into: handle)
            publish()
            // The sheet started again and loads by itself.
            guard handle === self.handle else { return }
        } while filter == .unread && isShort && hasMore && !loadFailed && !Task.isCancelled
    }

    /// For the row that came on screen.
    func loadMoreIfNeeded(after thread: LaunchedThread) async {
        guard isShort, hasMore, !isLoading, !loadFailed, threads.suffix(5).contains(where: { $0.id == thread.id }) else { return }
        await loadMore()
    }

    private func load(_ load: FfiSheetLoad, into handle: GroupSheetHandle) async {
        let place = Place(load.cursor)
        guard let client, sources.indices.contains(place.source) else {
            // Counts of a host that nobody can ask yet, as on the saved first screen.
            if thread.childCounts.group != nil, counts.total > held.count { _ = handle.failLoad(token: load.token) }
            else { _ = handle.finishLoad(token: load.token, threads: [], nextCursor: nil, remaining: 0) }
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

    /// These were read. One with newer activity than at the tap stays unread.
    func noteRead(_ read: [LaunchedThread]) {
        for thread in read where held[Self.key(thread)]?.sequence == thread.sequence {
            handle.upsert(threads: [thread.asRead.core])
            keep(thread.asRead)
        }
        publish()
    }

    // MARK: - State

    func close() {
        isClosed = true
        handle.dismiss()
        held = [:]
        liveKeys = []
        publish()
    }

    private static func key(_ thread: LaunchedThread) -> FfiSheetThreadKey {
        FfiSheetThreadKey(machineId: thread.thread.machineID, threadId: thread.id)
    }

    private func keep(_ thread: LaunchedThread) {
        let key = Self.key(thread)
        if let older = held[key], older.sequence > thread.sequence { return }
        held[key] = thread
    }

    private func publish() {
        let view = handle.view(filter: filter)
        let shown = view.threads.compactMap { held[$0] }
        if shown != threads { threads = shown }
        if hasMore != view.hasMore { hasMore = view.hasMore }
        if isLoading != view.isLoading { isLoading = view.isLoading }
        if loadFailed != view.loadFailed { loadFailed = view.loadFailed }
    }
}
