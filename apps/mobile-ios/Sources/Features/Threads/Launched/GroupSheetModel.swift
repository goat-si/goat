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

    @ObservationIgnored private let client: (any LaunchedGroupsClient)?
    @ObservationIgnored private let sources: [LaunchedGroupSource]
    @ObservationIgnored private let handle = GroupSheetHandle()
    @ObservationIgnored private var held: [FfiSheetThreadKey: LaunchedThread] = [:]
    @ObservationIgnored private var liveKeys: Set<FfiSheetThreadKey> = []

    nonisolated let id: String

    init(thread: ThreadSummary, counts: LaunchedGroupCounts, client: (any LaunchedGroupsClient)?) {
        id = thread.id
        self.thread = thread
        self.counts = counts
        self.client = client
        sources = client?.launchedGroupSources(threadID: thread.id, machineID: thread.machineID) ?? []
        filter = Self.firstFilter(counts)
    }

    /// What the sheet opens on.
    static func firstFilter(_ counts: LaunchedGroupCounts) -> FfiGroupFilter {
        if counts.running > 0 || counts.needsYou > 0 { return .running }
        return counts.unread > 0 ? .unread : .all
    }

    // MARK: - Threads the phone holds anyway

    /// The threads of this coordinator in the live list, as they are now.
    func takeLive(_ children: [LaunchedThread], coordinator: ThreadSummary?, counts: LaunchedGroupCounts?, nested: [String: LaunchedGroupCounts]) {
        if let coordinator, coordinator != thread { thread = coordinator }
        if let counts, counts != self.counts { self.counts = counts }
        if nested != nestedCounts { nestedCounts = nested }
        let keys = Set(children.map(Self.key))
        for gone in liveKeys.subtracting(keys) {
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
        repeat {
            guard let load = handle.beginLoad() else { return }
            publish()
            await self.load(load)
            publish()
        } while filter == .unread && isShort && hasMore && !loadFailed && !Task.isCancelled
    }

    /// For the row that came on screen.
    func loadMoreIfNeeded(after thread: LaunchedThread) async {
        guard isShort, hasMore, !isLoading, !loadFailed, threads.suffix(5).contains(where: { $0.id == thread.id }) else { return }
        await loadMore()
    }

    private func load(_ load: FfiSheetLoad) async {
        let place = Place(load.cursor)
        guard let client, sources.indices.contains(place.source) else {
            _ = handle.finishLoad(token: load.token, threads: [], nextCursor: nil, remaining: 0)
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
        for var thread in read where held[Self.key(thread)]?.sequence == thread.sequence {
            thread.thread = thread.thread.copying(unreadCount: 0)
            thread.lifecycle.isWoke = false
            thread.lifecycle.isMarkedUnread = false
            handle.upsert(threads: [thread.core])
            keep(thread)
        }
        publish()
    }

    // MARK: - State

    func close() {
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
