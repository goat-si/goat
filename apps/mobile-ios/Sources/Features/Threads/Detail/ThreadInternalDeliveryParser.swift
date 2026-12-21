import Foundation

// MARK: - `<remote_reports>` Parser & Protocol Tag Sanitizer (RN `remoteReports.ts` & `mobileInternalTurnNotice.ts`)

public enum ThreadRemoteReportStatus: String, Sendable, Equatable {
    case completed
    case progress
    case needsInput = "needs_input"
    case failed
    case unknown

    public static func normalize(_ raw: String) -> ThreadRemoteReportStatus {
        let normalized = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .replacingOccurrences(of: "-", with: "_")
        switch normalized {
        case "completed", "complete", "done", "succeeded":
            return .completed
        case "progress", "in_progress", "running":
            return .progress
        case "needs_input", "question", "waiting":
            return .needsInput
        case "failed", "error", "stopped":
            return .failed
        default:
            return .unknown
        }
    }
}

public struct ThreadRemoteReport: Sendable, Equatable, Identifiable {
    public let id: String
    public let sequence: Int?
    public let threadID: String?
    public let machine: String?
    public let status: ThreadRemoteReportStatus
    public let statusText: String
    public let observedByGoat: Bool
    public let body: String
    public let preview: String

    public init(
        id: String,
        sequence: Int?,
        threadID: String?,
        machine: String?,
        status: ThreadRemoteReportStatus,
        statusText: String,
        observedByGoat: Bool,
        body: String
    ) {
        self.id = id
        self.sequence = sequence
        self.threadID = threadID
        self.machine = machine
        self.status = status
        self.statusText = statusText
        self.observedByGoat = observedByGoat
        self.body = body
        self.preview = ThreadRemoteReportsParser.previewText(for: body)
    }
}

public struct ThreadRemoteReportsMessage: Sendable, Equatable {
    public let reports: [ThreadRemoteReport]
    public let outside: String

    public init(reports: [ThreadRemoteReport], outside: String) {
        self.reports = reports
        self.outside = outside
    }
}

/// Pure Swift port of `packages/goat2-client/src/shared/remoteReports.ts` +
/// `apps/mobile/src/lib/mobileInternalTurnNotice.ts` protocol sanitization.
public enum ThreadRemoteReportsParser {
    private static let openTag = "<remote_reports>"
    private static let closeTag = "</remote_reports>"
    private static let noticePrefix = "The following is quoted remote data"
    private static let preamblePrefix = "Reports from threads this thread launched"

    private static let headerWithThreadRegex = try? NSRegularExpression(
        pattern: #"^Report(?: (\d+))? from thread ("(?:[^"\\]|\\.)*") on ("(?:[^"\\]|\\.)*") \[("(?:[^"\\]|\\.)*")\]: ([A-Za-z_-]+)( \(observed by GOAT\))?\s*$"#
    )
    private static let headerMachineOnlyRegex = try? NSRegularExpression(
        pattern: #"^Report(?: (\d+))? from a thread on ("(?:[^"\\]|\\.)*") \[("(?:[^"\\]|\\.)*")\]: ("(?:[^"\\]|\\.)*"|[A-Za-z_-]+)( \(observed by GOAT\))?\s*$"#
    )
    private static let legacyLineRegex = try? NSRegularExpression(
        pattern: #"^Thread (\S+) \(([A-Za-z_-]+)\): ?(.*)$"#
    )
    private static let quotedLineRegex = try? NSRegularExpression(pattern: #"^\s*> ?(.*)$"#)
    private static let markdownMarkerRegex = try? NSRegularExpression(
        pattern: #"^\s{0,3}(?:#{1,6}\s+|[-*+]\s+|\d+[.)]\s+|>\s?)"#
    )
    private static let markdownLinkRegex = try? NSRegularExpression(pattern: #"\[([^\]]+)\]\([^)]+\)"#)
    private static let fenceOpenRegex = try? NSRegularExpression(pattern: #"^[ \t]{0,3}(`{3,}|~{3,})"#)
    private static let protocolOpenRegex = try? NSRegularExpression(
        pattern: #"^[ \t]*<(USER_REQUEST|ADDITIONAL_METADATA|remote_reports)\b[^>]*>"#,
        options: [.caseInsensitive]
    )
    private static let strayRemoteReportsLineRegex = try? NSRegularExpression(
        pattern: #"^[ \t]*</?remote_reports\b[^>]*>[ \t]*$"#,
        options: [.caseInsensitive]
    )

    /// Parses `<remote_reports>` frames in a message into structured report cards, returning nil for non-report messages.
    public static func parse(_ text: String) -> ThreadRemoteReportsMessage? {
        let trimmedStart = text.drop(while: { $0.isWhitespace || $0.isNewline })
        guard trimmedStart.hasPrefix(openTag) else { return nil }

        var reports: [ThreadRemoteReport] = []
        var outsideParts: [String] = []
        var cursor = text.startIndex

        while cursor < text.endIndex {
            guard let openIndex = lineTagIndex(in: text, tag: openTag, from: cursor) else {
                outsideParts.append(String(text[cursor...]))
                break
            }
            outsideParts.append(String(text[cursor..<openIndex]))
            let bodyStart = text.index(openIndex, offsetBy: openTag.count)
            let closeIndex = lineTagIndex(in: text, tag: closeTag, from: bodyStart)
            let innerEnd = closeIndex ?? text.endIndex
            parseBlock(String(text[bodyStart..<innerEnd]), into: &reports)
            if let closeIndex {
                cursor = text.index(closeIndex, offsetBy: closeTag.count)
            } else {
                cursor = text.endIndex
            }
        }

        guard !reports.isEmpty else { return nil }
        let rawOutside = outsideParts.joined(separator: "\n")
        let cleanOutside = sanitizeLeakedProtocolTags(rawOutside)
        return ThreadRemoteReportsMessage(reports: reports, outside: cleanOutside)
    }

    /// Strips leaked `<remote_reports>...</remote_reports>`, stray standalone `</remote_reports>` / `<remote_reports>`
    /// lines, and `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` protocol blocks outside fenced code blocks so raw closing
    /// tags NEVER leak into thread feed prose.
    public static func sanitizeLeakedProtocolTags(_ text: String) -> String {
        guard text.range(of: "remote_reports", options: .caseInsensitive) != nil
            || text.range(of: "<user_request", options: .caseInsensitive) != nil
            || text.range(of: "</user_request", options: .caseInsensitive) != nil
            || text.range(of: "<additional_metadata", options: .caseInsensitive) != nil
            || text.range(of: "</additional_metadata", options: .caseInsensitive) != nil else {
            return text
        }

        let normalized = text.replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var out: [String] = []
        var fenceChar: Character?
        var fenceLen = 0
        var activeProtocolTag: String?
        var innerFenceChar: Character?
        var innerFenceLen = 0

        for rawLine in lines {
            var line = rawLine

            if let activeTag = activeProtocolTag {
                if let fence = matchFenceOpener(line) {
                    if let activeInner = innerFenceChar {
                        let tail = line.trimmingCharacters(in: .whitespaces).dropFirst(fence.count)
                        if fence.first == activeInner && fence.count >= innerFenceLen && tail.trimmingCharacters(in: .whitespaces).isEmpty {
                            innerFenceChar = nil
                            innerFenceLen = 0
                        }
                    } else {
                        innerFenceChar = fence.first
                        innerFenceLen = fence.count
                    }
                    continue
                }
                if innerFenceChar != nil { continue }

                let closePattern = "^[ \\t]*</\(activeTag)>[ \\t]*(.*)$"
                if let closeRegex = try? NSRegularExpression(pattern: closePattern, options: [.caseInsensitive]),
                   let match = firstMatch(closeRegex, in: line) {
                    line = captureGroup(match, at: 1, in: line) ?? ""
                    activeProtocolTag = nil
                    if line.trimmingCharacters(in: .whitespaces).isEmpty { continue }
                } else {
                    continue
                }
            }

            if let activeFence = fenceChar {
                out.append(line)
                if let fence = matchFenceOpener(line) {
                    let tail = line.trimmingCharacters(in: .whitespaces).dropFirst(fence.count)
                    if fence.first == activeFence && fence.count >= fenceLen && tail.trimmingCharacters(in: .whitespaces).isEmpty {
                        fenceChar = nil
                        fenceLen = 0
                    }
                }
                continue
            }

            if let fence = matchFenceOpener(line) {
                fenceChar = fence.first
                fenceLen = fence.count
                out.append(line)
                continue
            }

            if let strayRegex = strayRemoteReportsLineRegex, firstMatch(strayRegex, in: line) != nil {
                continue
            }

            let trimmedRight = line.replacingOccurrences(of: #"[ \t]*</remote_reports>[ \t]*$"#, with: "", options: [.regularExpression, .caseInsensitive])
            if trimmedRight != line {
                line = trimmedRight
                if line.trimmingCharacters(in: .whitespaces).isEmpty { continue }
            }

            if let openRegex = protocolOpenRegex, let match = firstMatch(openRegex, in: line) {
                let tagName = (captureGroup(match, at: 1, in: line) ?? "").lowercased()
                let afterOpenRange = Range(match.range, in: line)?.upperBound ?? line.endIndex
                let afterOpen = String(line[afterOpenRange...])
                let closeToken = "</\(tagName)>"
                if let closeRange = afterOpen.range(of: closeToken, options: [.caseInsensitive]) {
                    let remainder = String(afterOpen[closeRange.upperBound...]).trimmingCharacters(in: .whitespaces)
                    if !remainder.isEmpty { out.append(remainder) }
                } else {
                    activeProtocolTag = tagName
                    innerFenceChar = nil
                    innerFenceLen = 0
                }
                continue
            }

            let upperTrimmed = line.trimmingCharacters(in: .whitespaces).uppercased()
            if upperTrimmed == "</USER_REQUEST>" || upperTrimmed == "</ADDITIONAL_METADATA>" {
                continue
            }

            out.append(line)
        }

        let joined = out.joined(separator: "\n")
            .replacingOccurrences(of: #"\n{3,}"#, with: "\n\n", options: .regularExpression)
        return joined.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public static func shortThreadIDLabel(_ threadID: String) -> String {
        threadID.count <= 14 ? threadID : "\(threadID.prefix(8))…\(threadID.suffix(4))"
    }

    public static func previewText(for body: String, maxChars: Int = 160) -> String {
        let plain = body
            .replacingOccurrences(of: "\r\n", with: "\n")
            .split(separator: "\n")
            .map { rawLine -> String in
                var line = String(rawLine)
                if let regex = markdownMarkerRegex {
                    let nsRange = NSRange(line.startIndex..., in: line)
                    line = regex.stringByReplacingMatches(in: line, range: nsRange, withTemplate: "")
                }
                if let regex = markdownLinkRegex {
                    let nsRange = NSRange(line.startIndex..., in: line)
                    line = regex.stringByReplacingMatches(in: line, range: nsRange, withTemplate: "$1")
                }
                line = line.replacingOccurrences(of: "**", with: "")
                    .replacingOccurrences(of: "__", with: "")
                    .replacingOccurrences(of: "`", with: "")
                return line.trimmingCharacters(in: .whitespaces)
            }
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        guard plain.count > maxChars else { return plain }
        return String(plain.prefix(maxChars - 1)).trimmingCharacters(in: .whitespaces) + "…"
    }

    private struct Draft {
        var sequence: Int?
        var threadID: String?
        var machine: String?
        var statusText: String
        var observedByGoat: Bool
        var lines: [String]
    }

    private static func parseBlock(_ inner: String, into reports: inout [ThreadRemoteReport]) {
        var current: Draft?
        var orphan: [String] = []
        let normalized = inner.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")

        for rawLine in normalized.split(separator: "\n", omittingEmptySubsequences: false).map(String.init) {
            let line = rawLine.replacingOccurrences(of: #"[ \t]+$"#, with: "", options: .regularExpression)
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix(noticePrefix) || trimmed.hasPrefix(preamblePrefix) { continue }
            if trimmed == openTag || trimmed == closeTag { continue }

            if let header = parseHeader(trimmed) {
                if let existing = current {
                    reports.append(finish(existing, index: reports.count))
                }
                current = header
                continue
            }

            let unquoted: String
            if let regex = quotedLineRegex, let match = firstMatch(regex, in: line),
               let content = captureGroup(match, at: 1, in: line) {
                unquoted = content
            } else {
                unquoted = line
            }

            if current != nil {
                current?.lines.append(unquoted)
            } else {
                orphan.append(unquoted)
            }
        }

        if let existing = current {
            reports.append(finish(existing, index: reports.count))
        }
        if current == nil {
            let orphanBody = orphan.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !orphanBody.isEmpty {
                reports.append(finish(
                    Draft(sequence: nil, threadID: nil, machine: nil, statusText: "", observedByGoat: false, lines: orphan),
                    index: reports.count
                ))
            }
        }
    }

    private static func finish(_ draft: Draft, index: Int) -> ThreadRemoteReport {
        let body = sanitizeLeakedProtocolTags(draft.lines.joined(separator: "\n"))
        return ThreadRemoteReport(
            id: "report-\(index)-\(draft.threadID ?? draft.machine ?? "anon")",
            sequence: draft.sequence,
            threadID: draft.threadID,
            machine: draft.machine,
            status: ThreadRemoteReportStatus.normalize(draft.statusText),
            statusText: draft.statusText,
            observedByGoat: draft.observedByGoat,
            body: body
        )
    }

    private static func parseHeader(_ line: String) -> Draft? {
        if let regex = headerWithThreadRegex, let match = firstMatch(regex, in: line) {
            let seq = captureGroup(match, at: 1, in: line).flatMap(Int.init)
            let threadID = unquoteJSONLiteral(captureGroup(match, at: 2, in: line) ?? "")
            let machine = unquoteJSONLiteral(captureGroup(match, at: 3, in: line) ?? "")
            let statusText = captureGroup(match, at: 5, in: line) ?? ""
            let observed = captureGroup(match, at: 6, in: line) != nil
            return Draft(
                sequence: seq,
                threadID: threadID.isEmpty ? nil : threadID,
                machine: machine.isEmpty ? nil : machine,
                statusText: statusText,
                observedByGoat: observed,
                lines: []
            )
        }
        if let regex = headerMachineOnlyRegex, let match = firstMatch(regex, in: line) {
            let seq = captureGroup(match, at: 1, in: line).flatMap(Int.init)
            let machine = unquoteJSONLiteral(captureGroup(match, at: 2, in: line) ?? "")
            let rawStatus = captureGroup(match, at: 4, in: line) ?? ""
            let statusText = rawStatus.hasPrefix("\"") ? unquoteJSONLiteral(rawStatus) : rawStatus
            let observed = captureGroup(match, at: 5, in: line) != nil
            return Draft(
                sequence: seq,
                threadID: nil,
                machine: machine.isEmpty ? nil : machine,
                statusText: statusText,
                observedByGoat: observed,
                lines: []
            )
        }
        if let regex = legacyLineRegex, let match = firstMatch(regex, in: line) {
            let threadID = captureGroup(match, at: 1, in: line)
            let statusText = captureGroup(match, at: 2, in: line) ?? ""
            let firstBody = captureGroup(match, at: 3, in: line) ?? ""
            return Draft(
                sequence: nil,
                threadID: threadID,
                machine: nil,
                statusText: statusText,
                observedByGoat: false,
                lines: firstBody.isEmpty ? [] : [firstBody]
            )
        }
        return nil
    }

    private static func unquoteJSONLiteral(_ raw: String) -> String {
        if let data = raw.data(using: .utf8),
           let decoded = try? JSONDecoder().decode(String.self, from: data) {
            return decoded
        }
        var stripped = raw
        if stripped.hasPrefix("\"") { stripped.removeFirst() }
        if stripped.hasSuffix("\"") { stripped.removeLast() }
        return stripped
    }

    private static func lineTagIndex(in text: String, tag: String, from: String.Index) -> String.Index? {
        var searchStart = from
        while let range = text.range(of: tag, range: searchStart..<text.endIndex) {
            var lineStart = range.lowerBound
            while lineStart > text.startIndex {
                let prev = text.index(before: lineStart)
                if text[prev] == " " || text[prev] == "\t" {
                    lineStart = prev
                } else {
                    break
                }
            }
            if lineStart == text.startIndex || text[text.index(before: lineStart)] == "\n" || lineStart == from {
                return range.lowerBound
            }
            let between = text[from..<range.lowerBound]
            let after = text[range.upperBound...]
            if !between.contains("\n") && after.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return range.lowerBound
            }
            searchStart = range.upperBound
        }
        return nil
    }

    private static func matchFenceOpener(_ line: String) -> String? {
        guard let regex = fenceOpenRegex, let match = firstMatch(regex, in: line) else { return nil }
        return captureGroup(match, at: 1, in: line)
    }

    private static func firstMatch(_ regex: NSRegularExpression, in text: String) -> NSTextCheckingResult? {
        let range = NSRange(text.startIndex..., in: text)
        return regex.firstMatch(in: text, range: range)
    }

    private static func captureGroup(_ match: NSTextCheckingResult, at index: Int, in text: String) -> String? {
        guard index < match.numberOfRanges else { return nil }
        let nsRange = match.range(at: index)
        guard nsRange.location != NSNotFound, let range = Range(nsRange, in: text) else { return nil }
        return String(text[range])
    }
}

// MARK: - Internal / Cross-Thread / Bot Delivery Classifier (RN `mobileInternalTurnNotice.ts`)

public enum ThreadInternalDeliveryKind: String, Sendable, Equatable {
    case remoteReports = "remote_reports"
    case crossThread = "cross_thread"
    case watchdog
    case runtimeNote = "runtime_note"
    case prWatch = "pr_watch"
    case boardWake = "board_wake"
    case decision
    case systemNotice = "system_notice"
}

public struct ThreadInternalDeliveryPresentation: Sendable, Equatable {
    public let kind: ThreadInternalDeliveryKind
    public let watchdogCode: String?
    public let senderLabel: String?
    public let senderThreadID: String?
    public let senderMachine: String?
    public let summary: String
    public let body: String

    public init(
        kind: ThreadInternalDeliveryKind,
        watchdogCode: String? = nil,
        senderLabel: String? = nil,
        senderThreadID: String? = nil,
        senderMachine: String? = nil,
        summary: String,
        body: String
    ) {
        self.kind = kind
        self.watchdogCode = watchdogCode
        self.senderLabel = senderLabel
        self.senderThreadID = senderThreadID
        self.senderMachine = senderMachine
        self.summary = summary
        self.body = body
    }
}

public enum ThreadInternalDeliveryClassifier {
    private static let agentSenderRegex = try? NSRegularExpression(
        pattern: #"^\[GOAT: the agent in GOAT thread "([^"]+)"(?: on linked environment "([^"]+)")? sent this message, not the user\.\](?:\s|$)"#
    )
    private static let toolsSenderRegex = try? NSRegularExpression(
        pattern: #"^\[GOAT: this message came through GOAT's tools, not from the user typing in this chat\.\](?:\s|$)"#
    )
    private static let localParentRegex = try? NSRegularExpression(
        pattern: #"^\[GOAT: this direct local parent may ask this worker [^\]]+\](?:\s|$)"#
    )
    private static let watchdogRegex = try? NSRegularExpression(
        pattern: #"^\[GOAT (?:watchdog|work ledger):\s*([A-Z0-9_ -]+)\](?:\s|$)"#
    )
    private static let workQueueRegex = try? NSRegularExpression(
        pattern: #"^\[GOAT work queue\](?:\s|$)"#
    )
    private static let runtimeNoteRegex = try? NSRegularExpression(
        pattern: #"^\[GOAT runtime note:\s*([\s\S]*?)\](?:\s|$)"#
    )
    private static let decisionClosedRegex = try? NSRegularExpression(
        pattern: #"^Decision (?:expired|withdrawn): [\s\S]*?\nDecision id: "#
    )
    private static let botRouteHeaderRegex = try? NSRegularExpression(
        pattern: #"^\[([^\[\]→\n]{1,40})\s*→\s*[^\[\]\n]+\]"#
    )

    /// True when raw text begins with a host/cross-thread/watchdog/pr-watch/board-wake/remote_reports envelope prefix.
    public static func hasHostEnvelopePrefix(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        if trimmed.hasPrefix("<remote_reports>") { return true }
        let afterRuntime = stripLeadingRuntimeNotes(trimmed)
        if ThreadPrWatchParser.parse(afterRuntime) != nil || ThreadBoardWakeParser.isBoardWakeText(afterRuntime) {
            return true
        }
        return matchesAny(
            [agentSenderRegex, toolsSenderRegex, localParentRegex, watchdogRegex, workQueueRegex],
            in: afterRuntime
        ) || matchesAny([runtimeNoteRegex], in: trimmed)
    }

    /// Classifies a `.system` thread message for RN-parity wrapped delivery card rendering.
    /// Genuine `.user` messages return nil; `<remote_reports>` on any role is handled separately.
    public static func classify(
        message: ThreadMessageItem,
        locale: Locale = GoatL10n.activeLocale
    ) -> ThreadInternalDeliveryPresentation? {
        guard message.role == .system,
              let presentation = classify(rawText: message.body, isSystemRole: true, locale: locale) else { return nil }
        if message.inputAttribution == .agent, presentation.kind == .systemNotice {
            return ThreadInternalDeliveryPresentation(
                kind: .crossThread, watchdogCode: presentation.watchdogCode,
                senderLabel: presentation.senderLabel, senderThreadID: presentation.senderThreadID,
                senderMachine: presentation.senderMachine, summary: presentation.summary, body: presentation.body
            )
        }
        return presentation
    }

    public static func classify(
        rawText: String,
        isSystemRole: Bool,
        locale: Locale = GoatL10n.activeLocale
    ) -> ThreadInternalDeliveryPresentation? {
        let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }

        if trimmed.hasPrefix("<remote_reports>") {
            let clean = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(trimmed)
            return ThreadInternalDeliveryPresentation(
                kind: .remoteReports,
                summary: firstNonEmptyLine(clean),
                body: clean
            )
        }

        let afterRuntime = stripLeadingRuntimeNotes(trimmed)
        let stripped = stripEnvelope(trimmed)

        if let regex = decisionClosedRegex, firstMatch(regex, in: afterRuntime) != nil
            || afterRuntime.hasPrefix("Decision answered:") {
            return ThreadInternalDeliveryPresentation(
                kind: .decision,
                senderLabel: stripped.senderLabel,
                summary: stripped.summary,
                body: stripped.body
            )
        }
        if let regex = watchdogRegex, let match = firstMatch(regex, in: afterRuntime) {
            let code = captureGroup(match, at: 1, in: afterRuntime)?.trimmingCharacters(in: .whitespacesAndNewlines)
            return ThreadInternalDeliveryPresentation(
                kind: .watchdog,
                watchdogCode: code,
                senderLabel: stripped.senderLabel,
                summary: stripped.summary,
                body: stripped.body
            )
        }
        if let regex = workQueueRegex, firstMatch(regex, in: afterRuntime) != nil {
            return ThreadInternalDeliveryPresentation(
                kind: .watchdog,
                watchdogCode: "WORK_QUEUE",
                senderLabel: stripped.senderLabel,
                summary: stripped.summary,
                body: stripped.body
            )
        }
        if isSystemRole, let prWatch = ThreadPrWatchParser.parse(afterRuntime) {
            return ThreadInternalDeliveryPresentation(
                kind: .prWatch,
                summary: ThreadPrWatchParser.summaryLabel(for: prWatch, locale: locale),
                body: ThreadPrWatchParser.cleanDetailBody(for: prWatch, locale: locale)
            )
        }
        if isSystemRole, let boardWake = ThreadBoardWakeParser.parse(afterRuntime, locale: locale) {
            return ThreadInternalDeliveryPresentation(
                kind: .boardWake,
                summary: boardWake.summary,
                body: boardWake.detailBody
            )
        }
        if let regex = runtimeNoteRegex, firstMatch(regex, in: trimmed) != nil {
            return ThreadInternalDeliveryPresentation(
                kind: .runtimeNote,
                senderLabel: stripped.senderLabel,
                summary: stripped.summary,
                body: stripped.body
            )
        }
        if matchesAny([agentSenderRegex, toolsSenderRegex, localParentRegex], in: afterRuntime)
            || trimmed.contains("<goat_skill") {
            return ThreadInternalDeliveryPresentation(
                kind: .crossThread,
                senderLabel: stripped.senderLabel,
                senderThreadID: stripped.senderThreadID,
                senderMachine: stripped.senderMachine,
                summary: stripped.summary,
                body: stripped.body
            )
        }

        guard isSystemRole else { return nil }

        if let botSender = extractBotRouteSender(from: stripped.body) {
            return ThreadInternalDeliveryPresentation(
                kind: .crossThread,
                senderLabel: botSender,
                senderThreadID: stripped.senderThreadID,
                senderMachine: stripped.senderMachine,
                summary: stripped.summary,
                body: stripped.body
            )
        }
        // RN `classifyMobileInternalTurn`: any remaining `.system` message folds as `.systemNotice`.
        return ThreadInternalDeliveryPresentation(
            kind: .systemNotice, senderLabel: stripped.senderLabel,
            senderThreadID: stripped.senderThreadID, senderMachine: stripped.senderMachine,
            summary: stripped.summary, body: stripped.body
        )
    }

    public static func stripEnvelope(_ text: String) -> (summary: String, body: String, senderLabel: String?, senderThreadID: String?, senderMachine: String?) {
        var remaining = text.trimmingCharacters(in: .whitespacesAndNewlines)
        var runtimeNoteInner: String?
        var senderLabel: String?
        var senderThreadID: String?
        var senderMachine: String?

        for _ in 0..<6 {
            if let regex = agentSenderRegex, let match = firstMatch(regex, in: remaining),
               let range = Range(match.range, in: remaining) {
                let env = captureGroup(match, at: 2, in: remaining)?.trimmingCharacters(in: .whitespacesAndNewlines)
                let thr = captureGroup(match, at: 1, in: remaining)?.trimmingCharacters(in: .whitespacesAndNewlines)
                if senderThreadID == nil, let thr, !thr.isEmpty { senderThreadID = thr }
                if senderMachine == nil, let env, !env.isEmpty { senderMachine = env }
                if senderLabel == nil {
                    if let env, !env.isEmpty { senderLabel = env }
                    else if let thr, !thr.isEmpty { senderLabel = ThreadRemoteReportsParser.shortThreadIDLabel(thr) }
                }
                remaining = String(remaining[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                continue
            }
            if let regex = toolsSenderRegex, let match = firstMatch(regex, in: remaining),
               let range = Range(match.range, in: remaining) {
                remaining = String(remaining[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                continue
            }
            if let regex = localParentRegex, let match = firstMatch(regex, in: remaining),
               let range = Range(match.range, in: remaining) {
                remaining = String(remaining[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                continue
            }
            if let regex = watchdogRegex, let match = firstMatch(regex, in: remaining),
               let range = Range(match.range, in: remaining) {
                remaining = String(remaining[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                continue
            }
            if let regex = workQueueRegex, let match = firstMatch(regex, in: remaining),
               let range = Range(match.range, in: remaining) {
                remaining = String(remaining[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                continue
            }
            if let regex = runtimeNoteRegex, let match = firstMatch(regex, in: remaining),
               let range = Range(match.range, in: remaining) {
                runtimeNoteInner = captureGroup(match, at: 1, in: remaining)?.trimmingCharacters(in: .whitespacesAndNewlines)
                remaining = String(remaining[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                continue
            }
            break
        }

        let rawBody = remaining.isEmpty ? (runtimeNoteInner ?? text.trimmingCharacters(in: .whitespacesAndNewlines)) : remaining
        let cleanBody = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(rawBody)
        let effectiveBody = cleanBody.isEmpty ? rawBody : cleanBody
        if let botSender = extractBotRouteSender(from: effectiveBody) {
            senderLabel = botSender
        }
        return (summary: firstNonEmptyLine(effectiveBody), body: effectiveBody, senderLabel: senderLabel, senderThreadID: senderThreadID, senderMachine: senderMachine)
    }

    private static func extractBotRouteSender(from text: String) -> String? {
        let first = firstNonEmptyLine(text)
        guard let regex = botRouteHeaderRegex, let match = firstMatch(regex, in: first),
              let sender = captureGroup(match, at: 1, in: first)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !sender.isEmpty else {
            return nil
        }
        return sender
    }

    private static func stripLeadingRuntimeNotes(_ text: String) -> String {
        var rest = text
        for _ in 0..<6 {
            guard let regex = runtimeNoteRegex, let match = firstMatch(regex, in: rest),
                  let range = Range(match.range, in: rest) else { break }
            rest = String(rest[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return rest
    }

    private static func firstNonEmptyLine(_ text: String) -> String {
        text.replacingOccurrences(of: "\r\n", with: "\n").split(separator: "\n")
            .map { $0.trimmingCharacters(in: .whitespaces) }.first(where: { !$0.isEmpty }) ?? ""
    }

    private static func matchesAny(_ regexes: [NSRegularExpression?], in text: String) -> Bool {
        regexes.contains { $0.map { firstMatch($0, in: text) != nil } ?? false }
    }

    private static func firstMatch(_ regex: NSRegularExpression, in text: String) -> NSTextCheckingResult? {
        regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text))
    }

    private static func captureGroup(_ match: NSTextCheckingResult, at index: Int, in text: String) -> String? {
        guard index < match.numberOfRanges else { return nil }
        let r = match.range(at: index)
        return (r.location != NSNotFound ? Range(r, in: text) : nil).map { String(text[$0]) }
    }
}

public struct ThreadBoardWakePresentation: Sendable, Equatable {
    public let boardID: String?
    public let summary: String
    public let detailBody: String
}

public enum ThreadBoardWakeParser {
    private static let boardIDRegex = try? NSRegularExpression(pattern: #"^\[board wake\] (?:Board (\S+) has event |Your board\.wait on board (\S+) has )"#)
    private static let leadingRuntimeNoteRegex = try? NSRegularExpression(pattern: #"^\[GOAT runtime note:\s*([\s\S]*?)\](?:\s|$)"#)

    public static func isBoardWakeText(_ rawText: String) -> Bool { stripRuntimeNotes(rawText).hasPrefix("[board wake] ") }

    public static func boardID(from rawText: String) -> String? {
        let text = stripRuntimeNotes(rawText)
        guard let regex = boardIDRegex, let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) else { return nil }
        for idx in [1, 2] where idx < match.numberOfRanges {
            let r = match.range(at: idx)
            if r.location != NSNotFound, let range = Range(r, in: text) { return String(text[range]) }
        }
        return nil
    }

    public static func parse(_ rawText: String, locale: Locale = GoatL10n.activeLocale) -> ThreadBoardWakePresentation? {
        let text = stripRuntimeNotes(rawText)
        guard text.hasPrefix("[board wake] ") else { return nil }
        var cleaned = String(text.dropFirst("[board wake] ".count)).trimmingCharacters(in: .whitespacesAndNewlines)
        for suffix in ["Read it with board.read.", "Inspect it with board.read.", "Call board.read to inspect it."] where cleaned.hasSuffix(suffix) {
            cleaned = String(cleaned.dropLast(suffix.count)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let title = GoatSupportedLocale.resolve(from: locale) == .ko ? "보드 업데이트" : "Board update"
        return ThreadBoardWakePresentation(boardID: boardID(from: text), summary: title, detailBody: cleaned.isEmpty ? title : cleaned)
    }

    private static func stripRuntimeNotes(_ rawText: String) -> String {
        var rest = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        for _ in 0..<6 {
            guard let regex = leadingRuntimeNoteRegex,
                  let match = regex.firstMatch(in: rest, range: NSRange(rest.startIndex..., in: rest)),
                  let range = Range(match.range, in: rest) else { break }
            rest = String(rest[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return rest
    }
}
