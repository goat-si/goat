import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// The rules are in the Rust core (`crates/goat2-client-core/src/internal_delivery`). `swift test` on a Mac can run without it. Then nothing
// is a report or a delivery here, and every text stays as it is.

// MARK: - `<remote_reports>` and leaked protocol tags

public enum ThreadRemoteReportStatus: String, Sendable, Equatable {
    case completed, progress, needsInput = "needs_input", failed, unknown
}

public struct ThreadRemoteReport: Sendable, Equatable, Identifiable {
    public let id: String, sequence: Int?, threadID: String?, machine: String?
    public let status: ThreadRemoteReportStatus, statusText: String, observedByGoat: Bool
    public let body: String, preview: String

    public init(
        id: String, sequence: Int?, threadID: String?, machine: String?,
        status: ThreadRemoteReportStatus, statusText: String, observedByGoat: Bool, body: String, preview: String? = nil
    ) {
        self.id = id; self.sequence = sequence; self.threadID = threadID; self.machine = machine
        self.status = status; self.statusText = statusText; self.observedByGoat = observedByGoat
        self.body = body; self.preview = preview ?? ThreadRemoteReportsParser.previewText(for: body)
    }
}

public struct ThreadRemoteReportsMessage: Sendable, Equatable {
    public let reports: [ThreadRemoteReport]
    public let outside: String
    public init(reports: [ThreadRemoteReport], outside: String) { self.reports = reports; self.outside = outside }
}

public enum ThreadRemoteReportsParser {
    private static let markdownMarkerRegex = try? NSRegularExpression(pattern: #"^\s{0,3}(?:#{1,6}\s+|[-*+]\s+|\d+[.)]\s+|>\s?)"#)
    private static let markdownLinkRegex = try? NSRegularExpression(pattern: #"\[([^\]]+)\]\([^)]+\)"#)

    public static func parse(_ text: String) -> ThreadRemoteReportsMessage? {
        #if canImport(GoatClientCore)
        guard let ffi = GoatClientCore.parseRemoteReports(text: text) else { return nil }
        return mapFfiRemoteReports(ffi)
        #else
        return nil
        #endif
    }

    /// What a person sees of an assistant reply or a delivered body: leaked turn echoes after a silent marker and
    /// leaked protocol blocks come off. While `streaming`, a tag that has only started stays hidden.
    public static func sanitizeLeakedProtocolTags(_ text: String, streaming: Bool = false) -> String {
        #if canImport(GoatClientCore)
        return GoatClientCore.sanitizeAssistantReply(text: text, streaming: streaming)
        #else
        return text
        #endif
    }

    public static func shortThreadIDLabel(_ threadID: String) -> String {
        threadID.count <= 14 ? threadID : "\(threadID.prefix(8))…\(threadID.suffix(4))"
    }

    public static func previewText(for body: String, maxChars: Int = 160) -> String {
        let plain = InlineMarkScanner.strip(body).replacingOccurrences(of: "\r\n", with: "\n").split(separator: "\n").map { raw -> String in
            var line = String(raw)
            if let r = markdownMarkerRegex { line = r.stringByReplacingMatches(in: line, range: NSRange(line.startIndex..., in: line), withTemplate: "") }
            if let r = markdownLinkRegex { line = r.stringByReplacingMatches(in: line, range: NSRange(line.startIndex..., in: line), withTemplate: "$1") }
            return line.replacingOccurrences(of: "**", with: "").replacingOccurrences(of: "__", with: "").replacingOccurrences(of: "`", with: "").trimmingCharacters(in: .whitespaces)
        }.filter { !$0.isEmpty }.joined(separator: " ")
        return plain.count <= maxChars ? plain : String(plain.prefix(maxChars - 1)).trimmingCharacters(in: .whitespaces) + "…"
    }

    #if canImport(GoatClientCore)
    static func mapFfiRemoteReports(_ ffi: FfiRemoteReportsMessage) -> ThreadRemoteReportsMessage {
        let reports = ffi.reports.map { r in
            let status: ThreadRemoteReportStatus = switch r.status {
            case .completed: .completed; case .progress: .progress; case .needsInput: .needsInput
            case .failed: .failed; case .unknown: .unknown
            }
            return ThreadRemoteReport(
                id: r.id, sequence: r.sequence.map(Int.init), threadID: r.threadId, machine: r.machine,
                status: status, statusText: r.statusText, observedByGoat: r.observedByGoat, body: r.body, preview: r.preview
            )
        }
        return ThreadRemoteReportsMessage(reports: reports, outside: ffi.outside)
    }
    #endif
}

// MARK: - Internal / Cross-Thread / Bot Delivery Classifier (R-19C `internal_delivery_ffi`)

public enum ThreadInternalDeliveryKind: String, Sendable, Equatable {
    case remoteReports = "remote_reports", crossThread = "cross_thread", watchdog
    case runtimeNote = "runtime_note", prWatch = "pr_watch", boardWake = "board_wake", decision, systemNotice = "system_notice"
    case childWake = "child_wake"
}

public struct ThreadInternalDeliveryPresentation: Sendable, Equatable {
    public let kind: ThreadInternalDeliveryKind, watchdogCode: String?, senderLabel: String?
    public let senderThreadID: String?, senderMachine: String?, summary: String, body: String
    /// Raw host status of a `.childWake` (`completed`, `failed`, `interrupted`, ...); nil for every other kind.
    public let childStatus: String?
    /// The bot that wrote it. Set only when the host recorded the sending thread and the roster holds that thread's bot.
    public internal(set) var senderBot: CrossThreadBot?

    public init(
        kind: ThreadInternalDeliveryKind, watchdogCode: String? = nil, senderLabel: String? = nil,
        senderThreadID: String? = nil, senderMachine: String? = nil, summary: String, body: String, childStatus: String? = nil
    ) {
        self.kind = kind; self.watchdogCode = watchdogCode; self.senderLabel = senderLabel
        self.senderThreadID = senderThreadID; self.senderMachine = senderMachine; self.summary = summary; self.body = body
        self.childStatus = childStatus
    }

    /// The rule of `classify_internal_delivery`: a note in the text that names another thread is the sender's own words, so
    /// nothing it says about the sender counts.
    func recorded(sender: String?, bot: CrossThreadBot?) -> ThreadInternalDeliveryPresentation {
        guard let sender = CrossThreadText.trimmed(sender) else { return self }
        let agrees = senderThreadID == nil || senderThreadID == sender
        var delivery = ThreadInternalDeliveryPresentation(
            kind: kind, watchdogCode: watchdogCode,
            senderLabel: (agrees ? senderLabel : nil) ?? ThreadRemoteReportsParser.shortThreadIDLabel(sender),
            senderThreadID: sender, senderMachine: agrees ? senderMachine : nil, summary: summary, body: body, childStatus: childStatus
        )
        delivery.senderBot = bot
        return delivery
    }
}

/// A delegated child's wake header and the report below it (`packages/goat2-client/src/childSubagents.ts`,
/// `goat2-host-core` `wake_input` and `child_preparation.rs`).
struct ThreadChildWake: Sendable, Equatable {
    let childThreadID: String, title: String?, status: String, body: String
}

enum ThreadChildWakeParser {
    static let headerPrefix = "[child thread "
    private static let headerRegex = try? NSRegularExpression(
        pattern: #"\A\[child thread ([^\s\]]+) "([^\r\n]*)" (?:finished: ([^\]\r\n]+)|(workspace preparation failed))\][ \t]*(?:\r?\n|\z)"#,
        options: [.caseInsensitive]
    )

    /// Allocation-free check that `text` starts with the header, ignoring leading whitespace.
    static func mayStartWithHeader(_ text: String) -> Bool {
        text.drop(while: \.isWhitespace).range(of: headerPrefix, options: [.anchored, .caseInsensitive]) != nil
    }

    /// Parses the header at the start of `text`, after optional `[GOAT runtime note: ...]` envelopes. Callers own the
    /// origin check: the text alone cannot tell a host wake from a person's paste.
    static func parse(_ text: String) -> ThreadChildWake? {
        let candidate = ThreadInternalDeliveryClassifier.stripLeadingRuntimeNotes(text.trimmingCharacters(in: .whitespacesAndNewlines))
        guard mayStartWithHeader(candidate), let headerRegex,
              let match = headerRegex.firstMatch(in: candidate, range: NSRange(candidate.startIndex..., in: candidate)),
              let header = Range(match.range, in: candidate) else { return nil }
        func group(_ index: Int) -> String? {
            guard let range = Range(match.range(at: index), in: candidate) else { return nil }
            let value = candidate[range].trimmingCharacters(in: .whitespacesAndNewlines)
            return value.isEmpty ? nil : value
        }
        guard let childThreadID = group(1), let status = group(3) ?? group(4).map({ _ in "failed" }) else { return nil }
        let report = String(candidate[header.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
        return ThreadChildWake(
            childThreadID: childThreadID, title: group(2), status: status,
            body: ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(report)
        )
    }
}

public enum ThreadInternalDeliveryClassifier {
    public static func hasHostEnvelopePrefix(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        if ThreadChildWakeParser.parse(trimmed) != nil { return true }
        #if canImport(GoatClientCore)
        let afterRuntime = stripLeadingRuntimeNotes(trimmed)
        if GoatClientCore.parsePrWatchWake(text: afterRuntime) != nil || GoatClientCore.parseBoardWake(text: afterRuntime) != nil { return true }
        let input = FfiInternalDeliveryInput(
            text: trimmed, messageId: nil, createdBy: nil, senderThreadId: nil, creationSource: nil, scheduledTaskId: nil, hasGuest: false
        )
        guard let classified = GoatClientCore.classifyInternalDelivery(input: input) else { return false }
        switch classified.kind {
        case .automation:
            return false
        case .crossThread:
            return !afterRuntime.hasPrefix("<goat_skill")
        case .remoteReports, .prWatch, .boardWake, .watchdog, .runtimeNote, .decision, .systemNotice:
            return true
        }
        #else
        return false
        #endif
    }

    public static func classify(
        message: ThreadMessageItem, locale: Locale = GoatL10n.activeLocale, senderBot: CrossThreadBot? = nil
    ) -> ThreadInternalDeliveryPresentation? {
        // An agent-attributed input is never a person's message, whatever role it was projected with.
        if message.role == .user, message.inputAttribution == .agent, ThreadChildWakeParser.mayStartWithHeader(message.body) {
            return childWakePresentation(message.body)
        }
        let sender = message.inputAttribution == .agent ? message.senderThreadID : nil
        guard message.role == .system,
              let presentation = classify(
                  rawText: message.body, isSystemRole: true, locale: locale, senderThreadID: sender, senderBot: senderBot
              ) else { return nil }
        if message.inputAttribution == .agent, presentation.kind == .systemNotice {
            var delivery = ThreadInternalDeliveryPresentation(
                kind: .crossThread, watchdogCode: presentation.watchdogCode, senderLabel: presentation.senderLabel,
                senderThreadID: presentation.senderThreadID, senderMachine: presentation.senderMachine,
                summary: presentation.summary, body: presentation.body
            )
            delivery.senderBot = presentation.senderBot
            return delivery
        }
        return presentation
    }

    /// `senderThreadID` is the thread the host recorded as the sender and `senderBot` that thread's bot, looked up by the caller.
    public static func classify(
        rawText: String, isSystemRole: Bool, locale: Locale = GoatL10n.activeLocale,
        senderThreadID: String? = nil, senderBot: CrossThreadBot? = nil
    ) -> ThreadInternalDeliveryPresentation? {
        let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        // Before the Rust classifier, which reports the header as a generic cross-thread delivery and keeps it in the body.
        if let childWake = childWakePresentation(trimmed) { return childWake }
        #if canImport(GoatClientCore)
        let afterRuntime = stripLeadingRuntimeNotes(trimmed)
        let input = FfiInternalDeliveryInput(
            text: trimmed, messageId: nil, createdBy: isSystemRole ? "system" : nil,
            senderThreadId: senderThreadID, creationSource: nil, scheduledTaskId: nil, hasGuest: false,
            senderBotId: senderBot?.botID, senderBotName: senderBot?.name
        )
        guard let ffi = GoatClientCore.classifyInternalDelivery(input: input) else { return nil }
        if isSystemRole && ffi.kind == .runtimeNote {
            if GoatClientCore.parsePrWatchWake(text: afterRuntime) != nil, let prWatch = ThreadPrWatchParser.parse(afterRuntime) {
                return ThreadInternalDeliveryPresentation(
                    kind: .prWatch, summary: ThreadPrWatchParser.summaryLabel(for: prWatch, locale: locale),
                    body: ThreadPrWatchParser.cleanDetailBody(for: prWatch, locale: locale)
                )
            }
            if let bw = ThreadBoardWakeParser.parse(afterRuntime, locale: locale) {
                return ThreadInternalDeliveryPresentation(kind: .boardWake, summary: bw.summary, body: bw.detailBody)
            }
        }
        switch ffi.kind {
        case .prWatch:
            if isSystemRole, let prWatch = ThreadPrWatchParser.parse(afterRuntime) {
                return ThreadInternalDeliveryPresentation(
                    kind: .prWatch, summary: ThreadPrWatchParser.summaryLabel(for: prWatch, locale: locale),
                    body: ThreadPrWatchParser.cleanDetailBody(for: prWatch, locale: locale)
                )
            }
            return ThreadInternalDeliveryPresentation(kind: .prWatch, summary: ffi.summary, body: ffi.body)
        case .boardWake:
            if let bw = ThreadBoardWakeParser.parse(afterRuntime, locale: locale) {
                return ThreadInternalDeliveryPresentation(kind: .boardWake, summary: bw.summary, body: bw.detailBody)
            }
            return ThreadInternalDeliveryPresentation(kind: .boardWake, summary: ffi.summary, body: ffi.body)
        case .remoteReports:
            let clean = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(trimmed)
            return ThreadInternalDeliveryPresentation(kind: .remoteReports, summary: firstNonEmptyLine(clean), body: clean)
        case .watchdog:
            return ThreadInternalDeliveryPresentation(kind: .watchdog, watchdogCode: ffi.watchdogCode, senderLabel: ffi.senderLabel, senderThreadID: ffi.senderThreadId, senderMachine: ffi.senderMachine, summary: ffi.summary, body: ffi.body)
        case .runtimeNote:
            return ThreadInternalDeliveryPresentation(kind: .runtimeNote, senderLabel: ffi.senderLabel, senderThreadID: ffi.senderThreadId, senderMachine: ffi.senderMachine, summary: ffi.summary, body: ffi.body)
        case .decision:
            return ThreadInternalDeliveryPresentation(kind: .decision, senderLabel: ffi.senderLabel, senderThreadID: ffi.senderThreadId, senderMachine: ffi.senderMachine, summary: ffi.summary, body: ffi.body)
        case .crossThread:
            var delivery = ThreadInternalDeliveryPresentation(kind: .crossThread, senderLabel: ffi.senderLabel, senderThreadID: ffi.senderThreadId, senderMachine: ffi.senderMachine, summary: ffi.summary, body: ffi.body)
            delivery.senderBot = ffi.senderIsBot ? senderBot : nil
            return delivery
        case .systemNotice, .automation:
            // Rust names a sender here only when the text starts with a bot route.
            let kind: ThreadInternalDeliveryKind = ffi.senderLabel != nil ? .crossThread : .systemNotice
            return ThreadInternalDeliveryPresentation(kind: kind, senderLabel: ffi.senderLabel, senderThreadID: ffi.senderThreadId, senderMachine: ffi.senderMachine, summary: ffi.summary, body: ffi.body)
        }
        #else
        return nil
        #endif
    }

    private static func childWakePresentation(_ text: String) -> ThreadInternalDeliveryPresentation? {
        guard let wake = ThreadChildWakeParser.parse(text) else { return nil }
        return ThreadInternalDeliveryPresentation(
            kind: .childWake, senderLabel: wake.title, senderThreadID: wake.childThreadID,
            summary: firstNonEmptyLine(wake.body), body: wake.body, childStatus: wake.status
        )
    }

    static func stripLeadingRuntimeNotes(_ text: String) -> String {
        #if canImport(GoatClientCore)
        return GoatClientCore.stripLeadingRuntimeNotes(text: text)
        #else
        return text
        #endif
    }

    private static func firstNonEmptyLine(_ text: String) -> String {
        text.replacingOccurrences(of: "\r\n", with: "\n").split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.first(where: { !$0.isEmpty }) ?? ""
    }
}

public struct ThreadBoardWakePresentation: Sendable, Equatable {
    public let boardID: String?, summary: String, detailBody: String
}

public enum ThreadBoardWakeParser {
    private static let instructionFooters = ["Read it with board.read.", "Inspect it with board.read.", "Call board.read to inspect it."]

    private static func stripInstructionFooters(_ body: String) -> String {
        var cleaned = body.trimmingCharacters(in: .whitespacesAndNewlines)
        for suffix in instructionFooters where cleaned.hasSuffix(suffix) {
            cleaned = String(cleaned.dropLast(suffix.count)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return cleaned
    }

    public static func isBoardWakeText(_ rawText: String) -> Bool {
        #if canImport(GoatClientCore)
        let text = ThreadInternalDeliveryClassifier.stripLeadingRuntimeNotes(rawText.trimmingCharacters(in: .whitespacesAndNewlines))
        return GoatClientCore.parseBoardWake(text: text) != nil
        #else
        return false
        #endif
    }

    public static func parse(_ rawText: String, locale: Locale = GoatL10n.activeLocale) -> ThreadBoardWakePresentation? {
        #if canImport(GoatClientCore)
        let title = GoatL10n.sourceText("Board update", locale: locale)
        let text = ThreadInternalDeliveryClassifier.stripLeadingRuntimeNotes(rawText.trimmingCharacters(in: .whitespacesAndNewlines))
        guard let ffi = GoatClientCore.parseBoardWake(text: text) else { return nil }
        let cleaned = stripInstructionFooters(ffi.body)
        return ThreadBoardWakePresentation(boardID: ffi.boardId, summary: title, detailBody: cleaned.isEmpty ? title : cleaned)
        #else
        return nil
        #endif
    }
}
