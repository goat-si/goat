import Foundation

/// What "Work locally" started, on disk, so that a restart neither starts the same messages twice nor forgets that they went on
/// elsewhere (audit P3-A1). Android keeps the same record (`ThreadWorkLocallyJournal.kt`).
final class ThreadWorkLocallyJournal: @unchecked Sendable {
    struct Entry: Codable, Equatable {
        /// The command as it was sent. Nil once the thread's messages went on elsewhere.
        var start: LocalThreadStart?
        var firstSentAt: Date
    }

    static let shared = ThreadWorkLocallyJournal(file: defaultFile)
    /// The host knows a command it answered for 30 minutes (`dedupe_cache.rs`). Later the same command starts a second thread.
    static let repeatWindow: TimeInterval = 25 * 60
    static let limit = 512

    private let file: URL
    private let lock = NSLock()
    private var entries: [String: Entry]?

    init(file: URL) { self.file = file }

    private static var defaultFile: URL {
        // Tests share the app's storage, and what one of them moved must not count in the next run.
        if NSClassFromString("XCTestCase") != nil {
            return FileManager.default.temporaryDirectory.appendingPathComponent("goat-work-locally-\(UUID().uuidString).json")
        }
        let folder = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory
        return folder.appendingPathComponent("goat-work-locally.json")
    }

    private static func key(_ thread: GoatThreadRef) -> String { "\(thread.environmentId)::\(thread.threadId)" }

    /// The start that was sent and not answered.
    func unanswered(_ thread: GoatThreadRef) throws -> Entry? {
        try lock.withLock { try read()[Self.key(thread)].flatMap { $0.start == nil ? nil : $0 } }
    }

    /// While the file cannot be read nothing says that the messages did not go on elsewhere.
    func hasMoved(_ thread: GoatThreadRef) -> Bool {
        lock.withLock {
            guard let entries = try? read() else { return true }
            return entries[Self.key(thread)].map { $0.start == nil } ?? false
        }
    }

    func willSend(_ start: LocalThreadStart, for thread: GoatThreadRef, now: Date = Date()) throws {
        try change { $0[Self.key(thread)] = Entry(start: start, firstSentAt: now) }
    }

    func moved(_ thread: GoatThreadRef, now: Date = Date()) throws {
        try change(evenWithoutDisk: true) { $0[Self.key(thread)] = Entry(start: nil, firstSentAt: now) }
    }

    /// The computer was removed from this phone. What a start said goes; that a thread moved stays, since it may be paired again.
    func discardStarts(environmentID: String) throws {
        try change { $0 = $0.filter { key, entry in entry.start == nil || (!key.hasPrefix("\(environmentID)::") && entry.start?.transportEnvironmentID != environmentID) } }
    }

    func forget(_ thread: GoatThreadRef) throws { try change { $0[Self.key(thread)] = nil } }

    private func read() throws -> [String: Entry] {
        if let entries { return entries }
        guard FileManager.default.fileExists(atPath: file.path) else {
            entries = [:]
            return [:]
        }
        let data = try Data(contentsOf: file)
        guard let read = try? JSONDecoder().decode([String: Entry].self, from: data) else {
            // Damaged. It is set aside, or no thread could work locally any more.
            GoatCoreLog.warning("The record of locally started threads was damaged and is set aside.")
            let aside = file.appendingPathExtension("damaged")
            try? FileManager.default.removeItem(at: aside)
            try FileManager.default.moveItem(at: file, to: aside)
            return [:]
        }
        entries = read
        return read
    }

    /// A start that is not on disk must not count as sent: it did not leave. A thread that moved counts either way, for as long as
    /// the app runs.
    private func change(evenWithoutDisk: Bool = false, _ change: (inout [String: Entry]) -> Void) throws {
        try lock.withLock {
            var next = try read()
            change(&next)
            if next.count > Self.limit {
                for key in next.sorted(by: { $0.value.firstSentAt < $1.value.firstSentAt }).prefix(next.count - Self.limit).map(\.key) { next[key] = nil }
            }
            if evenWithoutDisk { entries = next }
            try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            var options: Data.WritingOptions = [.atomic]
            #if os(iOS)
            options.insert(.completeFileProtectionUntilFirstUserAuthentication)
            #endif
            try JSONEncoder().encode(next).write(to: file, options: options)
            entries = next
        }
    }
}
