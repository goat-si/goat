import Foundation

/// How a piece of a bot's work ended, as one folded row of its chat.
public struct GoatBotWorkResult: Sendable, Equatable, Hashable {
    public enum Source: Sendable, Equatable, Hashable { case worker, routine }
    public enum Outcome: Sendable, Equatable, Hashable { case completed, failed, stopped, ended }

    public let source: Source
    public let title: String
    public let outcome: Outcome
    /// What the worker said, as Markdown. Empty when it said nothing.
    public let report: String
    public let threadID: String?
    public let machineID: String?

    public init(source: Source, title: String, outcome: Outcome, report: String, threadID: String? = nil, machineID: String? = nil) {
        self.source = source
        self.title = title
        self.outcome = outcome
        self.report = report
        self.threadID = threadID
        self.machineID = machineID
    }

    /// What Copy, Quote and Find read.
    var plainText: String { report.isEmpty ? title : title + "\n\n" + report }
}

/// Finds the results among a bot chat's `user.notified` lines. The host writes them itself when a bot does not report in time
/// (guards/promise_and_reports.rs format_child_fallback, scheduler runner/watch.rs). A bot can write the same words, so words
/// alone never make a result: the line names the work (`work`), or it is the host's own fallback and repeats the summary of a
/// `child.reported` line before it. Any doubt leaves the line a message, because it may be the only answer the person gets.
struct GoatBotWorkResultFold {
    private struct Report {
        let threadID: String
        let runID: String?
        let outcome: GoatBotWorkResult.Outcome
        let summary: String
        var isUsed = false
    }

    private var reports: [Report] = []
    private let botMachineID: String?

    init(botMachineID: String?) { self.botMachineID = botMachineID }

    /// A `child.reported` line. Lines come in log order.
    mutating func record(_ entry: [String: Any]) {
        guard let threadID = Self.words(entry["childThreadId"]) else { return }
        reports.append(Report(
            threadID: threadID, runID: Self.words(entry["childRunId"]), outcome: Self.outcome(Self.words(entry["status"]) ?? ""),
            summary: (entry["summary"] as? String) ?? ""
        ))
    }

    /// The result a `user.notified` line stands for, or nil when it is a message.
    mutating func result(for entry: [String: Any]) -> GoatBotWorkResult? {
        guard (Self.words(entry["kind"])?.lowercased() ?? "result") == "result", let text = Self.words(entry["text"]) else { return nil }
        if let work = entry["work"] as? [String: Any] { return named(work, text: text) }
        guard Self.words(entry["source"])?.lowercased() == "fallback" else { return nil }
        return worker(text) ?? Self.routine(text)
    }

    // MARK: The line names the work

    private mutating func named(_ work: [String: Any], text: String) -> GoatBotWorkResult? {
        let kind = Self.words(work["kind"])?.lowercased()
        guard kind == "child" || kind == "schedule", let title = Self.words(work["title"]),
              let state = Self.words(work["state"])?.lowercased(), !Self.asksThePerson(state) else { return nil }
        let threadID = Self.words(work["threadId"])
        if kind == "schedule" {
            let hostLine = Self.routine(text)
            return GoatBotWorkResult(
                source: .routine, title: title, outcome: Self.outcome(state), report: hostLine?.report ?? text,
                threadID: threadID, machineID: botMachineID
            )
        }
        let runID = Self.words(work["runId"])
        let report = threadID.flatMap { id in
            reports.lastIndex { $0.threadID == id && (runID == nil || $0.runID == nil || $0.runID == runID) }
        }
        if let report { reports[report].isUsed = true }
        return GoatBotWorkResult(
            source: .worker, title: title, outcome: Self.outcome(state),
            report: report.map { Self.trimmed(reports[$0].summary) } ?? Self.afterHead(of: text, title: title),
            threadID: threadID, machineID: botMachineID
        )
    }

    /// The words after "title state: ", in any language.
    private static func afterHead(of text: String, title: String) -> String {
        guard text.hasPrefix(title) else { return text }
        let rest = text.dropFirst(title.count)
        guard let colon = rest.range(of: ": ") else { return "" }
        return trimmed(String(rest[colon.upperBound...]))
    }

    // MARK: The line of a host that does not name it

    private mutating func worker(_ text: String) -> GoatBotWorkResult? {
        for index in reports.indices.reversed() where !reports[index].isUsed {
            let report = reports[index]
            let said = Self.trimmed(Self.cut(report.summary))
            let tail = " " + Self.hostWord(report.outcome) + (said.isEmpty ? "." : ": " + said)
            guard text.hasSuffix(tail) else { continue }
            let title = Self.trimmed(String(text.dropLast(tail.count)))
            guard !title.isEmpty else { continue }
            reports[index].isUsed = true
            return GoatBotWorkResult(
                source: .worker, title: title, outcome: report.outcome, report: Self.trimmed(report.summary),
                threadID: report.threadID, machineID: botMachineID
            )
        }
        return nil
    }

    /// The host's own line for a routine that said nothing: "Scheduled task 'X' completed." or "... failed: reason".
    private static func routine(_ text: String) -> GoatBotWorkResult? {
        let head = "Scheduled task '", done = "' completed.", failed = "' failed: "
        guard text.hasPrefix(head) else { return nil }
        let rest = text.dropFirst(head.count)
        if rest.hasSuffix(done), !rest.contains("\n"), rest.count > done.count {
            return GoatBotWorkResult(source: .routine, title: String(rest.dropLast(done.count)), outcome: .completed, report: "")
        }
        guard let cut = rest.range(of: failed), cut.lowerBound > rest.startIndex, !rest[..<cut.lowerBound].contains("\n") else { return nil }
        return GoatBotWorkResult(
            source: .routine, title: String(rest[..<cut.lowerBound]), outcome: .failed, report: trimmed(String(rest[cut.upperBound...]))
        )
    }

    /// The host cuts a summary at 240 characters, the last one an ellipsis.
    private static func cut(_ summary: String) -> String {
        let characters = summary.unicodeScalars
        guard characters.count > 240 else { return summary }
        return String(String.UnicodeScalarView(characters.prefix(239))) + "…"
    }

    private static func hostWord(_ outcome: GoatBotWorkResult.Outcome) -> String {
        switch outcome {
        case .completed: "finished"
        case .failed: "failed"
        case .stopped: "stopped"
        case .ended: "ended"
        }
    }

    private static func outcome(_ state: String) -> GoatBotWorkResult.Outcome {
        switch state.lowercased() {
        case "completed", "finished", "succeeded", "success", "done": .completed
        case "failed", "error": .failed
        case "interrupted", "interrupted_by_restart", "stopped", "cancelled", "canceled": .stopped
        default: .ended
        }
    }

    /// Work that waits for an answer is never folded away.
    private static func asksThePerson(_ state: String) -> Bool {
        ["needs_input", "needs_you", "needs_approval", "waiting", "blocked"].contains(state)
    }

    private static func words(_ value: Any?) -> String? {
        (value as? String).map(trimmed).flatMap { $0.isEmpty ? nil : $0 }
    }

    private static func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
}

extension GoatBotChatRow {
    var workResult: GoatBotWorkResult? {
        if case .workResult(let result) = kind { return result }
        return nil
    }

    /// Something the bot's side said: its own words, or the result of its work.
    var isBotMessage: Bool { kind == .bot || workResult != nil }
}

/// A run that ended in an error, as a sentence. The error's own words stay behind Details.
enum GoatBotRunFailure {
    static func sentence(_ raw: String, _ locale: Locale) -> String {
        let words = raw.lowercased()
        func names(_ parts: String...) -> Bool { parts.contains { words.contains($0) } }
        if names("usage limit", "rate limit", "rate_limit", "quota", "too many requests") { return BotL10n.chatErrorLimit(locale) }
        if names("unauthorized", "not logged in", "sign in", "sign-in", "authentication", "invalid api key") { return BotL10n.chatErrorSignIn(locale) }
        return BotL10n.chatErrorOther(locale)
    }

    static func row(id: String, raw: String, at date: Date) -> GoatBotChatRow {
        GoatBotChatRow(id: id, kind: .bot, text: sentence(raw, GoatL10n.activeLocale), createdAt: date, isFailure: true, failureDetail: raw)
    }
}
