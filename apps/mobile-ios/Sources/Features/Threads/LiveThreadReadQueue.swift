import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Reads of this phone that their computers have not confirmed, kept in a file. The rules are in the core
/// (thread_reads/queue.rs). Nothing here has a timer.
final class LiveThreadReadQueue: @unchecked Sendable {
    private let lock = NSLock()
    private let fileURL: URL?
    private let core: any ReadQueueHandleProtocol
    /// How far each waiting read reaches, by scoped thread id.
    private var _sequences: [String: UInt64]
    private var routes: Set<FfiReadRoute> = []
    private var connections: [String: String] = [:]
    /// Linked machines with waiting reads that were offline when their host last spoke of them.
    private var offline: Set<FfiReadRoute> = []
    private var visits: [String: Date] = [:]
    /// When threads that were snoozed were last read, in host milliseconds. Without it they count as woken again after a restart.
    private var _wakesSeen: [String: Int64] = [:]
    private static let mostWakesSeen = 500
    /// Writes the file away from the main thread, in order.
    private static let writer = DispatchQueue(label: "si.goat.mobile.waiting-reads", qos: .userInitiated)

    init(fileURL: URL?) {
        self.fileURL = fileURL
        core = ReadQueueHandle(saved: fileURL.flatMap { url in Self.writer.sync { try? String(contentsOf: url, encoding: .utf8) } })
        _sequences = Self.sequences(of: core)
        routes = Set(core.routes())
        if let data = wakesFileURL.flatMap({ url in Self.writer.sync { try? Data(contentsOf: url) } }) {
            _wakesSeen = (try? JSONDecoder().decode([String: Int64].self, from: data)) ?? [:]
        }
    }

    private var wakesFileURL: URL? { fileURL?.deletingPathExtension().appendingPathExtension("wakes.json") }

    /// Whether a waiting read reaches the end of a card.
    static func covers(_ appliedSeq: UInt64, readHere: UInt64?) -> Bool {
        // Asked for every thread of a list, and most lists have no waiting read.
        readHere != nil && !threadShowsUnread(cardUnread: true, appliedSeq: appliedSeq, readHere: readHere)
    }

    static func live(bundleIdentifier: String) -> LiveThreadReadQueue {
        // Tests share one folder of this Mac, so a read of one run would still count in the next.
        guard NSClassFromString("XCTestCase") == nil else { return LiveThreadReadQueue(fileURL: nil) }
        // The system may empty the caches folder, and a read that was not sent must stay.
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory
        let folder = base.appendingPathComponent("goat-reads-\(bundleIdentifier.isEmpty ? "si.goat.mobile" : bundleIdentifier)", isDirectory: true)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return LiveThreadReadQueue(fileURL: folder.appendingPathComponent("waiting-reads.json"))
    }

    var sequences: [String: UInt64] { lock.withLock { _sequences } }
    var wakesSeen: [String: Int64] { lock.withLock { _wakesSeen } }

    func noteWakeSeen(_ scopedID: String, atMs: Int64) {
        lock.withLock {
            guard _wakesSeen[scopedID].map({ $0 < atMs }) ?? true else { return }
            _wakesSeen[scopedID] = atMs
            if _wakesSeen.count > Self.mostWakesSeen, let oldest = _wakesSeen.min(by: { $0.value < $1.value })?.key { _wakesSeen[oldest] = nil }
            guard let wakesFileURL else { return }
            let seen = _wakesSeen
            Self.writer.async {
                do { try JSONEncoder().encode(seen).write(to: wakesFileURL, options: .atomic) }
                catch { GoatCoreLog.warning("Visits were not saved: \(error)") }
            }
        }
    }

    var isEmpty: Bool { lock.withLock { _sequences.isEmpty } }

    /// Gives back the threads that could not be kept.
    func note(_ targets: [ThreadReadTarget]) -> [String] {
        change { core.note(marks: targets.map(\.mark)) }
    }

    func forget(_ scopedIDs: [String]) {
        guard !isEmpty else { return }
        change { core.forget(keys: scopedIDs) }
    }

    func forgetHost(_ environmentID: String) {
        change { core.forgetHost(hostId: environmentID) }
        lock.withLock { connections[environmentID] = nil }
    }

    func isReady(_ environmentID: String, socketID: String) -> Bool { lock.withLock { connections[environmentID] == socketID } }

    func hostReady(_ environmentID: String, socketID: String, status: LiveHostStatusCapabilities) {
        lock.withLock { connections[environmentID] = socketID }
        core.hostReady(hostId: environmentID, connection: socketID, takesBatches: status.markReadMany, forwardsReads: status.remoteMarkRead)
    }

    func hostGone(_ environmentID: String) {
        lock.withLock { connections[environmentID] = nil }
        core.hostGone(hostId: environmentID)
    }

    /// The host sent news. True when reads can go out that could not before.
    func hostSpoke(_ environmentID: String, isOnline: (_ nodeID: String) -> Bool) -> Bool {
        let mine = lock.withLock { routes.filter { $0.hostId == environmentID } }
        guard !mine.isEmpty else { return false }
        let now = Self.nowMs
        var isDue = false
        for route in mine {
            if let nodeID = route.nodeId, !isOnline(nodeID) {
                lock.withLock { _ = offline.insert(route) }
            } else if lock.withLock({ offline.remove(route) }) != nil {
                if core.machineBack(route: route) { isDue = true }
            } else {
                if core.machineHeard(route: route, nowMs: now) { isDue = true }
            }
        }
        return isDue
    }

    func setVisit(_ date: Date?, of scopedIDs: some Sequence<String>) {
        guard let date else { return }
        lock.withLock { for id in scopedIDs { visits[id] = date } }
    }

    func takeVisit(_ scopedID: String) -> Date? { lock.withLock { visits.removeValue(forKey: scopedID) } }

    func nextCommands() -> [FfiReadCommand] { core.nextCommands() }

    /// `marking` changes the cards while the reads still cover them, so no thread shows as unread in between.
    func finish(
        _ command: FfiReadCommand, answer: String?, errorCode: String?, isOnline: (_ nodeID: String) -> Bool,
        marking: (_ read: [FfiReadMark]) -> Void = { _ in }
    ) -> FfiReadOutcome {
        let outcome = core.finish(token: command.token, isBatch: command.isBatch, answerJson: answer, errorCode: errorCode, nowMs: Self.nowMs)
        // Its return is news even when its host said that it is away before this read.
        if answer == nil, let route = command.marks.first?.route, let nodeID = route.nodeId, !isOnline(nodeID) {
            lock.withLock { _ = offline.insert(route) }
        }
        marking(outcome.read)
        change {}
        return outcome
    }

    private func change<Result>(_ body: () -> Result) -> Result {
        lock.withLock {
            let result = body()
            let before = _sequences
            _sequences = Self.sequences(of: core)
            let routesBefore = routes
            routes = Set(core.routes())
            guard before != _sequences || routesBefore != routes else { return result }
            offline.formIntersection(routes)
            if let fileURL {
                let saved = Data(core.save().utf8)
                Self.writer.async {
                    do { try saved.write(to: fileURL, options: .atomic) }
                    catch { GoatCoreLog.warning("Waiting reads were not saved: \(error)") }
                }
            }
            return result
        }
    }

    private static func sequences(of core: any ReadQueueHandleProtocol) -> [String: UInt64] {
        Dictionary(core.waiting().map { ($0.key, $0.seq) }, uniquingKeysWith: max)
    }

    private static var nowMs: UInt64 { UInt64(max(0, Date().timeIntervalSince1970 * 1000)) }
}

private extension ThreadReadTarget {
    var mark: FfiReadMark {
        FfiReadMark(
            key: scopedID, route: FfiReadRoute(hostId: environmentID, nodeId: machine?.nodeID), machineName: machine?.name,
            threadId: rawThreadID, seq: sequence
        )
    }
}
