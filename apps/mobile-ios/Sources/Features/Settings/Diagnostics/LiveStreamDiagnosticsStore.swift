import Foundation
import Observation

/// Observable live thread-stream diagnostics store (RN `threadStreamDiagnostics.ts` parity).
/// Observes `.goatLiveThreadDidChange` notifications to populate the Diagnostics "Thread streams"
/// section with live metadata-only telemetry (ids, counts, revisions, reply lengths, UTC times —
/// NEVER message content).
@Observable
@MainActor
public final class LiveStreamDiagnosticsStore: StreamDiagnosticsSource {
    public static let shared = LiveStreamDiagnosticsStore(observeNotifications: true)

    /// Idempotent startup hook ensuring the shared store is observing live thread stream events.
    public static func install() {
        _ = shared
    }

    private static let maxEntries = 20
    private static let maxTransitions = 12

    private struct ThreadStreamTelemetry: Sendable {
        let key: String
        let environmentID: String
        let threadID: String
        var openedAt: Date
        var lastEventAt: Date
        var liveEvents: Int
        var deltaEvents: Int
        var updateEvents: Int
        var lastRevision: UInt64?
        var lastEventKind: String
        var latestReplyItemID: String?
        var latestReplyChars: Int
        var latestReplyIsFinal: Bool
        var latestReplyAt: Date?
        var transitions: [(at: Date, label: String)]
    }

    /// The text of the Diagnostics page. It is written when someone reads it: a streaming reply records an event for every
    /// piece, and nearly always nobody has the page open.
    public var entries: [String] {
        let revision = revision
        if let written, written.revision == revision { return written.entries }
        let entries = formattedEntries()
        written = (revision, entries)
        #if DEBUG
        timesWritten += 1
        #endif
        return entries
    }

    /// Counts the changes. The page follows it by reading the entries.
    private var revision: UInt64 = 0
    #if DEBUG
    /// For the test that a streaming reply writes nothing.
    @ObservationIgnored private(set) var timesWritten = 0
    /// For the test that streaming deltas perform zero redaction FFI/regex work while Diagnostics is closed.
    @ObservationIgnored private(set) var redactionCount = 0
    #endif
    @ObservationIgnored private var written: (revision: UInt64, entries: [String])?
    @ObservationIgnored private var redactedIDCache: [String: String] = [:]
    @ObservationIgnored private var manualEntries: [String] = []
    @ObservationIgnored private var telemetryByKey: [String: ThreadStreamTelemetry] = [:]
    @ObservationIgnored private var telemetryOrder: [String] = []
    @ObservationIgnored private let clock: @MainActor () -> Date
    @ObservationIgnored private let notificationCenter: NotificationCenter
    @ObservationIgnored private nonisolated(unsafe) var observerToken: (any NSObjectProtocol)?

    public init(
        entries: [String] = [],
        observeNotifications: Bool = false,
        notificationCenter: NotificationCenter = .default,
        clock: @escaping @MainActor () -> Date = { Date() }
    ) {
        self.manualEntries = entries.map { DiagnosticsRedactor.redact($0) }
        self.notificationCenter = notificationCenter
        self.clock = clock
        if observeNotifications {
            startObserving()
        }
    }

    deinit {
        if let token = observerToken {
            notificationCenter.removeObserver(token)
        }
    }

    /// Manually records a preformatted diagnostic block (redacted and bounded to 20 entries).
    public func record(_ formattedBlock: String) {
        let trimmed = formattedBlock.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        manualEntries.insert(DiagnosticsRedactor.redact(trimmed), at: 0)
        if manualEntries.count > Self.maxEntries {
            manualEntries.removeLast(manualEntries.count - Self.maxEntries)
        }
        revision &+= 1
    }

    /// Records a structured live thread stream event (metadata only — never message text).
    /// Defers `DiagnosticsRedactor.redact` to lazy read in `formattedEntries()` so streaming deltas
    /// incur zero UniFFI/JSON/regex overhead on `@MainActor` while Diagnostics is closed.
    public func recordThreadStreamEvent(
        environmentID: String,
        threadID: String,
        deltaItemID: String? = nil,
        deltaOffsetUTF16: UInt64? = nil,
        deltaCharCount: Int? = nil,
        deltaIsFinal: Bool? = nil,
        deltaRevision: UInt64? = nil
    ) {
        let rawEnv = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let rawThread = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawThread.isEmpty else { return }
        let envLabel = rawEnv.isEmpty ? "unknown" : rawEnv
        let key = "\(envLabel)\u{0000}\(rawThread)"
        let now = clock()

        let isDelta = deltaItemID != nil || deltaCharCount != nil || deltaIsFinal != nil || deltaOffsetUTF16 != nil
        let eventKind: String = {
            if let deltaIsFinal {
                return deltaIsFinal ? "delta.final" : "delta"
            }
            return isDelta ? "delta" : "thread.updated"
        }()

        var record: ThreadStreamTelemetry
        if let existing = telemetryByKey[key] {
            record = existing
        } else {
            record = ThreadStreamTelemetry(
                key: key,
                environmentID: envLabel,
                threadID: rawThread,
                openedAt: now,
                lastEventAt: now,
                liveEvents: 0,
                deltaEvents: 0,
                updateEvents: 0,
                lastRevision: nil,
                lastEventKind: eventKind,
                latestReplyItemID: nil,
                latestReplyChars: 0,
                latestReplyIsFinal: false,
                latestReplyAt: nil,
                transitions: [(at: now, label: "opened")]
            )
        }

        record.lastEventAt = now
        record.liveEvents += 1
        if isDelta {
            record.deltaEvents += 1
        } else {
            record.updateEvents += 1
        }
        if let deltaRevision {
            record.lastRevision = deltaRevision
        }
        record.lastEventKind = eventKind

        if isDelta {
            let trimmedItemID = deltaItemID?.trimmingCharacters(in: .whitespacesAndNewlines)
            let sameReply = trimmedItemID == nil || record.latestReplyItemID == nil || trimmedItemID == record.latestReplyItemID
            if let trimmedItemID, !trimmedItemID.isEmpty {
                record.latestReplyItemID = trimmedItemID
            }
            let chunkLen = max(0, deltaCharCount ?? 0)
            let baseOffset = deltaOffsetUTF16.map { Int(clamping: $0) }
            if let baseOffset {
                let (sum, overflow) = baseOffset.addingReportingOverflow(chunkLen)
                let endOffset = overflow ? Int.max : sum
                record.latestReplyChars = sameReply ? max(record.latestReplyChars, endOffset) : endOffset
            } else if sameReply {
                let (sum, overflow) = record.latestReplyChars.addingReportingOverflow(chunkLen)
                record.latestReplyChars = overflow ? Int.max : sum
            } else {
                record.latestReplyChars = chunkLen
            }
            record.latestReplyIsFinal = deltaIsFinal ?? false
            record.latestReplyAt = now
        }

        let transitionLabel: String = {
            if let rev = deltaRevision {
                return "\(eventKind) #\(rev)"
            }
            return eventKind
        }()
        if record.transitions.last?.label != transitionLabel || record.transitions.count < 2 {
            record.transitions.append((at: now, label: transitionLabel))
            if record.transitions.count > Self.maxTransitions {
                record.transitions.removeFirst(record.transitions.count - Self.maxTransitions)
            }
        }

        telemetryByKey[key] = record
        telemetryOrder.removeAll { $0 == key }
        telemetryOrder.insert(key, at: 0)
        while telemetryOrder.count > Self.maxEntries {
            let evicted = telemetryOrder.removeLast()
            telemetryByKey.removeValue(forKey: evicted)
        }
        revision &+= 1
    }

    public func reset() {
        manualEntries.removeAll()
        telemetryByKey.removeAll()
        telemetryOrder.removeAll()
        redactedIDCache.removeAll()
        revision &+= 1
    }

    public func currentReport() -> String {
        entries.isEmpty ? CrashLogCopy.threadStreamEmpty : entries.joined(separator: "\n\n")
    }

    public func lines() -> [String] {
        entries
    }

    private func startObserving() {
        guard observerToken == nil else { return }
        observerToken = notificationCenter.addObserver(
            forName: .goatLiveThreadDidChange,
            object: nil,
            queue: nil
        ) { [weak self] notification in
            guard let info = notification.userInfo else { return }
            let envID = (info["environmentId"] as? String) ?? ""
            let rawThreadID = (info["rawThreadId"] as? String)
                ?? (info["threadId"] as? String)
                ?? ""
            guard !rawThreadID.isEmpty else { return }
            let deltaItemID = info["deltaItemId"] as? String
            let deltaOffsetUTF16 = (info["deltaOffsetUtf16"] as? UInt64)
                ?? (info["deltaOffsetUtf16"] as? NSNumber)?.uint64Value
            // Privacy invariant: measure length ONLY; never retain or emit message body text.
            let deltaCharCount = (info["deltaText"] as? String)?.utf16.count
            let deltaIsFinal = info["deltaIsFinal"] as? Bool
            let deltaRevision = (info["deltaRevision"] as? UInt64)
                ?? (info["deltaRevision"] as? NSNumber)?.uint64Value

            if Thread.isMainThread {
                MainActor.assumeIsolated {
                    self?.recordThreadStreamEvent(
                        environmentID: envID,
                        threadID: rawThreadID,
                        deltaItemID: deltaItemID,
                        deltaOffsetUTF16: deltaOffsetUTF16,
                        deltaCharCount: deltaCharCount,
                        deltaIsFinal: deltaIsFinal,
                        deltaRevision: deltaRevision
                    )
                }
            } else {
                // Preserve strict FIFO delivery order across rapid background-thread stream posts.
                DispatchQueue.main.async { [weak self] in
                    MainActor.assumeIsolated {
                        self?.recordThreadStreamEvent(
                            environmentID: envID,
                            threadID: rawThreadID,
                            deltaItemID: deltaItemID,
                            deltaOffsetUTF16: deltaOffsetUTF16,
                            deltaCharCount: deltaCharCount,
                            deltaIsFinal: deltaIsFinal,
                            deltaRevision: deltaRevision
                        )
                    }
                }
            }
        }
    }

    private func redactedIdentifier(_ raw: String) -> String {
        if let cached = redactedIDCache[raw] { return cached }
        let scrubbed = DiagnosticsRedactor.redact(raw)
        #if DEBUG
        redactionCount += 1
        #endif
        if redactedIDCache.count >= 256 {
            redactedIDCache.removeAll(keepingCapacity: true)
        }
        redactedIDCache[raw] = scrubbed
        return scrubbed
    }

    private func formattedEntries() -> [String] {
        var combined = telemetryOrder.compactMap { key -> String? in
            guard let record = telemetryByKey[key] else { return nil }
            let envID = redactedIdentifier(record.environmentID)
            let thrID = redactedIdentifier(record.threadID)
            let itemID = record.latestReplyItemID.map(redactedIdentifier)
            return Self.formatTelemetry(record, environmentID: envID, threadID: thrID, latestReplyItemID: itemID)
        }
        combined.append(contentsOf: manualEntries)
        if combined.count > Self.maxEntries {
            combined = Array(combined.prefix(Self.maxEntries))
        }
        return combined
    }

    private static func formatTelemetry(
        _ record: ThreadStreamTelemetry,
        environmentID: String,
        threadID: String,
        latestReplyItemID: String?
    ) -> String {
        let revPart = record.lastRevision.map { "#\($0)" } ?? "-"
        let replyLine: String
        if let itemID = latestReplyItemID, !itemID.isEmpty {
            let state = record.latestReplyIsFinal ? "final" : "streaming"
            let timeText = formatUTCTime(record.latestReplyAt)
            replyLine = "  latest reply \(itemID): \(record.latestReplyChars) chars (\(state)) at \(timeText)"
        } else {
            replyLine = "  latest reply: none received while open"
        }
        let recent = record.transitions
            .map { "\($0.label) \(formatUTCTime($0.at))" }
            .joined(separator: ", ")
        return [
            "Thread \(threadID) (environment \(environmentID))",
            "  status: live",
            "  events: \(record.liveEvents) live (\(record.deltaEvents) deltas, \(record.updateEvents) updates); last \(revPart) \(record.lastEventKind) at \(formatUTCTime(record.lastEventAt))",
            replyLine,
            "  recent: \(recent)",
        ].joined(separator: "\n")
    }

    private static func formatUTCTime(_ date: Date?) -> String {
        guard let date else { return "never" }
        let iso = CrashReportText.iso8601(date)
        guard iso.count >= 19 else { return iso }
        let start = iso.index(iso.startIndex, offsetBy: 11)
        let end = iso.index(iso.startIndex, offsetBy: 19)
        return "\(iso[start..<end]) UTC"
    }
}
