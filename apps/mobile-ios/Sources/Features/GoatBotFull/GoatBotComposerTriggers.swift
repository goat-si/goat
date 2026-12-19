import Foundation

// The GOAT Bot composer's / and @ suggestions (RN features/goat-bot/goatBotComposerTriggers.ts), on the shared trigger
// detection, scoring and range replacement from AgentAwareness/ComposerTrigger*.swift. A bot message carries text only,
// so a pick becomes text the bot can read (@machine, a goat-thread link) or a phone action (/clear).
// Not here because the app has no source for them yet (P8A1-06):
// - $skills and provider slash commands: RN reads the bot provider's skills and commands from the server config
//   (useGoatBotTriggerSources.ts:37-63); the client has no server-config or provider-skills call.
// - /model: RN needs a model menu and Model settings (GoatBotComposer.tsx:179-182); the client has no model catalog
//   for a bot and GOAT Bot has no model settings route.
// - @bot rows: RN makes the picked bot the message's recipient (GoatBotComposer.tsx:200-205,
//   GoatBotComposerPane.tsx:444-456); GoatBotFullServicing.send carries no recipient.

/// RN GOAT_BOT_SUGGESTION_LIMIT.
let goatBotSuggestionLimit = 6

public struct GoatBotTriggerMachine: Sendable, Equatable {
    public let id: String
    public let label: String

    public init(id: String, label: String) {
        self.id = id
        self.label = label
    }
}

public struct GoatBotTriggerThread: Sendable, Equatable {
    public let id: String
    public let title: String
    /// The machine holding it when it is not the bot's own; nil on the bot's machine.
    public let machine: String?
    /// The id of the machine holding it.
    public let machineID: String?

    public init(id: String, title: String, machine: String?, machineID: String? = nil) {
        self.id = id
        self.title = title
        self.machine = machine
        self.machineID = machineID
    }
}

/// What @ can mention. Threads are newest first.
public struct GoatBotTriggerSources: Sendable, Equatable {
    public var machines: [GoatBotTriggerMachine]
    public var threads: [GoatBotTriggerThread]

    public init(machines: [GoatBotTriggerMachine], threads: [GoatBotTriggerThread]) {
        self.machines = machines
        self.threads = threads
    }
}

public struct GoatBotSuggestion: Sendable, Equatable, Identifiable {
    public enum Kind: Sendable, Equatable { case machine, thread, command }
    public enum Action: Sendable, Equatable { case clear }

    public let id: String
    public let kind: Kind
    public let label: String
    public let description: String
    /// Text that replaces the trigger; nil for a phone action, which leaves no text behind.
    public let insert: String?
    public let action: Action?
}

/// RN formatThreadLink (packages/shared/src/threadLinks.ts:195-206) with the goat-thread://v1/ prefix.
func goatBotThreadLink(id: String, title: String) -> String {
    let href = "goat-thread://v1/" + id
    let cleaned = title
        .replacingOccurrences(of: #"[\[\]\\\r\n]"#, with: " ", options: .regularExpression)
        .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
        .trimmingCharacters(in: .whitespaces)
    let destination = href.contains("(") || href.contains(")") ? "<\(href)>" : href
    return "[\(cleaned.isEmpty ? id : cleaned)](\(destination))"
}

private func machineSuggestion(_ machine: GoatBotTriggerMachine) -> GoatBotSuggestion {
    let handle = machine.label.trimmingCharacters(in: .whitespacesAndNewlines)
        .replacingOccurrences(of: #"\s+"#, with: "-", options: .regularExpression)
    return GoatBotSuggestion(id: "machine:\(machine.id)", kind: .machine, label: machine.label, description: "Machine",
                             insert: "@" + handle, action: nil)
}

private func threadSuggestion(_ thread: GoatBotTriggerThread) -> GoatBotSuggestion {
    let title = thread.title.trimmingCharacters(in: .whitespacesAndNewlines)
    let label = title.isEmpty ? thread.id : title
    let link = goatBotThreadLink(id: thread.id, title: label)
    // Another machine's thread id resolves only there, so the bot is told where it lives.
    return GoatBotSuggestion(
        id: "thread:\(thread.id)",
        kind: .thread,
        label: label,
        description: thread.machine.map { "Thread · \($0)" } ?? "Thread",
        insert: thread.machine.map { "\(link) (on \($0))" } ?? link,
        action: nil
    )
}

private func mentionSuggestions(_ sources: GoatBotTriggerSources, query rawQuery: String) -> [GoatBotSuggestion] {
    let query = rawQuery.trimmingCharacters(in: .whitespacesAndNewlines)
    if query.isEmpty {
        // A bare @: up to two machines, then recent threads.
        return sources.machines.prefix(2).map(machineSuggestion) + sources.threads.map(threadSuggestion)
    }
    var scored: [(item: GoatBotSuggestion, score: Double, tier: Int, order: Int)] = []
    for (order, machine) in sources.machines.enumerated() {
        if let score = scoreTriggerCandidate(query: query, primary: machine.label) {
            scored.append((machineSuggestion(machine), score, 1, order))
        }
    }
    for (order, thread) in sources.threads.enumerated() {
        if let score = scoreTriggerCandidate(query: query, primary: thread.title, secondary: [(thread.id, 0.5)]) {
            scored.append((threadSuggestion(thread), score, 2, order))
        }
    }
    return scored
        .sorted { ($0.score, -$0.tier, -$0.order) > ($1.score, -$1.tier, -$1.order) }
        .map(\.item)
}

private func commandSuggestions(_ trigger: ComposerTrigger, canClear: Bool) -> [GoatBotSuggestion] {
    let query = trigger.query.replacingOccurrences(of: #"^/+"#, with: "", options: .regularExpression)
    guard canClear, trigger.rangeStart == 0 else { return [] }
    let clear = GoatBotSuggestion(id: "command:clear", kind: .command, label: "/clear",
                                  description: "Clear context and start a fresh session", insert: nil, action: .clear)
    // Names only: an unknown command closes the menu.
    return scoreTriggerCandidate(query: query, primary: "clear") == nil ? [] : [clear]
}

/// What the menu lists for a trigger, best first; empty when nothing matches (RN goatBotSuggestions).
func goatBotSuggestions(trigger: ComposerTrigger, sources: GoatBotTriggerSources, canClear: Bool) -> [GoatBotSuggestion] {
    let all: [GoatBotSuggestion]
    switch trigger.kind {
    case .path: all = mentionSuggestions(sources, query: trigger.query)
    case .slashCommand: all = commandSuggestions(trigger, canClear: canClear)
    case .skill, .pullRequest: all = []
    }
    return Array(all.prefix(goatBotSuggestionLimit))
}
