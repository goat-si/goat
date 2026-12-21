import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

let goatBotSuggestionLimit = 6

public struct GoatBotTriggerMachine: Sendable, Equatable {
    public let id, label: String
    public init(id: String, label: String) { self.id = id; self.label = label }
}

public struct GoatBotTriggerThread: Sendable, Equatable {
    public let id, title: String
    public let machine, machineID: String?
    public init(id: String, title: String, machine: String?, machineID: String? = nil) {
        self.id = id; self.title = title; self.machine = machine; self.machineID = machineID
    }
}

public struct GoatBotTriggerSources: Sendable, Equatable {
    public var machines: [GoatBotTriggerMachine]
    public var threads: [GoatBotTriggerThread]
    public init(machines: [GoatBotTriggerMachine], threads: [GoatBotTriggerThread]) {
        self.machines = machines; self.threads = threads
    }
}

public struct GoatBotSuggestion: Sendable, Equatable, Identifiable {
    public enum Kind: Sendable, Equatable { case machine, thread, command }
    public enum Action: Sendable, Equatable { case clear }
    public let id, label, description: String
    public let kind: Kind
    public let insert: String?
    public let action: Action?
}

/// Delegates trigger extraction to Rust `composer_extract_trigger` (`composer_outbox_ffi/state.rs:34`).
func goatBotExtractTrigger(text: String, cursorUTF16: Int) -> ComposerTrigger? {
    #if canImport(GoatClientCore)
    guard let m = GoatClientCore.composerExtractTrigger(text: text, cursorUtf16: UInt32(clamping: max(0, cursorUTF16))) else { return nil }
    let kind: ComposerTriggerKind = switch m.kind { case .mention: .path; case .slashCommand: .slashCommand; case .skill: .skill }
    return ComposerTrigger(kind: kind, query: m.kind == .mention ? m.rawQuery : m.query, rangeStart: Int(m.rangeStartUtf16), rangeEnd: Int(m.rangeEndUtf16))
    #else
    return detectComposerTrigger(text: text, cursorUTF16: cursorUTF16)
    #endif
}

/// Delegates trigger token replacement to Rust `composer_replace_trigger_token` (`composer_outbox_ffi/state.rs:42`).
func goatBotReplaceTriggerToken(
    text: String, start: Int, end: Int, insertion: String, appendSpace: Bool = true, swallowTrailingSpace: Bool? = nil
) -> (text: String, cursorUTF16: Int) {
    #if canImport(GoatClientCore)
    let r = GoatClientCore.composerReplaceTriggerToken(
        text: text, rangeStartUtf16: UInt32(clamping: max(0, start)), rangeEndUtf16: UInt32(clamping: max(0, end)),
        insertion: insertion, appendSpace: appendSpace, swallowTrailingSpace: swallowTrailingSpace ?? appendSpace
    )
    return (r.text, Int(r.cursorUtf16))
    #else
    return replaceTriggerRange(text: text, start: start, end: end, insertion: insertion, appendSpace: appendSpace, swallowTrailingSpace: swallowTrailingSpace)
    #endif
}

func goatBotThreadLink(id: String, title: String) -> String {
    let href = "goat-thread://v1/" + id
    let cleaned = title.components(separatedBy: CharacterSet(charactersIn: "[]\\\r\n")).joined(separator: " ")
        .split(whereSeparator: \.isWhitespace).joined(separator: " ")
    return "[\(cleaned.isEmpty ? id : cleaned)](\((href.contains("(") || href.contains(")")) ? "<\(href)>" : href))"
}

private func machineSuggestion(_ m: GoatBotTriggerMachine) -> GoatBotSuggestion {
    GoatBotSuggestion(id: "machine:\(m.id)", label: m.label, description: "Machine", kind: .machine,
                      insert: "@" + m.label.split(whereSeparator: \.isWhitespace).joined(separator: "-"), action: nil)
}

private func threadSuggestion(_ t: GoatBotTriggerThread) -> GoatBotSuggestion {
    let label = t.title.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue ?? t.id
    let link = goatBotThreadLink(id: t.id, title: label)
    return GoatBotSuggestion(
        id: "thread:\(t.id)", label: label, description: t.machine.map { "Thread · \($0)" } ?? "Thread",
        kind: .thread, insert: t.machine.map { "\(link) (on \($0))" } ?? link, action: nil
    )
}

func goatBotSuggestions(trigger: ComposerTrigger, sources: GoatBotTriggerSources, canClear: Bool) -> [GoatBotSuggestion] {
    switch trigger.kind {
    case .path:
        let q = trigger.query.trimmingCharacters(in: .whitespacesAndNewlines)
        if q.isEmpty {
            return Array((sources.machines.prefix(2).map(machineSuggestion) + sources.threads.map(threadSuggestion)).prefix(goatBotSuggestionLimit))
        }
        let mHits = sources.machines.enumerated().compactMap { i, m in scoreTriggerCandidate(query: q, primary: m.label).map { (machineSuggestion(m), $0, 1, i) } }
        let tHits = sources.threads.enumerated().compactMap { i, t in scoreTriggerCandidate(query: q, primary: t.title, secondary: [(t.id, 0.5)]).map { (threadSuggestion(t), $0, 2, i) } }
        return Array((mHits + tHits).sorted { ($0.1, -$0.2, -$0.3) > ($1.1, -$1.2, -$1.3) }.prefix(goatBotSuggestionLimit).map(\.0))
    case .slashCommand:
        let q = String(trigger.query.drop(while: { $0 == "/" }))
        guard canClear, trigger.rangeStart == 0, scoreTriggerCandidate(query: q, primary: "clear") != nil else { return [] }
        return [GoatBotSuggestion(id: "command:clear", label: "/clear", description: "Clear context and start a fresh session", kind: .command, insert: nil, action: .clear)]
    case .skill, .pullRequest: return []
    }
}
