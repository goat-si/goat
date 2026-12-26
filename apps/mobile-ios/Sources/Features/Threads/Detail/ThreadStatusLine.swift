import Foundation

/// What goes on beside the conversation, in one line above the composer (owner's Option A, 2026-12-23): the goal, the agents and
/// the background work. The state and the agents always show. Time, tokens and names give way when there is no room.
/// Computer use, the browser tabs and the devices join it (JUN, 2026-12-26), so nothing else stacks above the composer.
struct ThreadStatusLine: Equatable {
    enum Symbol: String {
        case goal = "target", attention = "exclamationmark.circle", agents = "person.2", task = "terminal", watch = "eye", persistence = "infinity"
        case computer = "desktopcomputer", computerStopped = "slash.circle", browser = "globe", device = "iphone"
    }

    /// What Stop on the line ends. Never the running turn, which has its Stop in the composer. `computerUse` is Emergency Stop.
    enum Stop: Equatable { case agents, tasks, choose, computerUse }

    enum Persistence: Equatable { case running, paused }

    /// The agent uses the computer now, or this phone stopped it.
    enum ComputerUse: Equatable {
        case active(target: String?)
        case stopped
    }

    struct Agents: Equatable {
        var live: Int
        var total: Int
    }

    struct Task: Equatable {
        var label: String
        var isWatch = false
    }

    struct Facts: Equatable {
        var goal: ThreadProviderGoalSnapshot?
        /// The turn runs, so an active goal is being pursued.
        var isWorking = false
        /// A finished goal shows until the next message.
        var showsFinishedGoal = false
        var agents: Agents?
        /// Background work that is no agent.
        var tasks: [Task] = []
        var persistence: Persistence?
        var stop: Stop?
        var isStopping = false
        /// Shown only while it can be stopped. Its Emergency Stop takes the line's stop.
        var computerUse: ComputerUse?
        var isStoppingComputer = false
        /// Agent tabs and devices of the thread whose live view can open.
        var browserTabs = 0
        var devices = 0
    }

    struct Part: Equatable {
        var text: String
        /// When it gives way: 1 first. Nil never does.
        var goes: Int?
        /// What stays of it then.
        var short: String?
    }

    let symbol: Symbol
    let parts: [Part]
    let stop: Stop?
    let isStopping: Bool

    /// How often something can give way.
    static let steps = 3

    static func resolve(_ facts: Facts, locale: Locale) -> ThreadStatusLine? {
        var parts: [Part] = [], symbol: Symbol?
        func add(_ icon: Symbol, _ new: [Part]) {
            guard !new.isEmpty else { return }
            symbol = symbol ?? icon
            parts += new
        }
        let words = ThreadStatusCopy(locale: locale)
        switch facts.computerUse {
        case .active(let target): add(.computer, [Part(text: ThreadComputerUseL10n.controlling(target, locale))])
        case .stopped: add(.computerStopped, [Part(text: ThreadComputerUseL10n.stopped(locale)), Part(text: ThreadComputerUseL10n.resumeOnDesktop(locale), goes: 1)])
        case nil: break
        }
        if let goal = facts.goal {
            let usage = [
                goal.tokensUsed.flatMap { $0 > 0 ? Part(text: ThreadStatusCopy.count($0), goes: 2) : nil },
                words.duration(goal.timeUsedSeconds).map { Part(text: $0, goes: 1) },
            ].compactMap(\.self)
            let state = Part(text: words.state(of: goal, isWorking: facts.isWorking))
            if goal.needsAttention {
                add(.attention, [state] + usage)
            } else if goal.status == "active", facts.isWorking {
                add(.goal, [state] + usage)
            }
        }
        if let agents = facts.agents { add(.agents, [Part(text: words.agents(agents))]) }
        if let first = facts.tasks.first {
            let count = words.tasks(facts.tasks.count)
            add(first.isWatch ? .watch : .task, [facts.tasks.count == 1 ? Part(text: words.running(first.label), goes: 3, short: count) : Part(text: count)])
        }
        if let goal = facts.goal, !goal.needsAttention, !(goal.status == "active" && facts.isWorking),
           goal.status != "complete" || facts.showsFinishedGoal {
            add(.goal, [Part(text: words.state(of: goal, isWorking: false))])
        }
        if let persistence = facts.persistence { add(.persistence, [Part(text: words.persistence(persistence))]) }
        if facts.browserTabs > 0 { add(.browser, [Part(text: words.tabs(facts.browserTabs))]) }
        if facts.devices > 0 { add(.device, [Part(text: words.devices(facts.devices))]) }
        guard let symbol else { return nil }
        if case .active = facts.computerUse {
            return ThreadStatusLine(symbol: symbol, parts: parts, stop: .computerUse, isStopping: facts.isStoppingComputer)
        }
        return ThreadStatusLine(symbol: symbol, parts: parts, stop: facts.stop, isStopping: facts.isStopping)
    }

    /// The line after `step` things gave way.
    func text(step: Int = 0) -> String {
        parts.compactMap { part in
            guard let goes = part.goes, goes <= step else { return part.text }
            return part.short
        }.joined(separator: " · ")
    }
}

extension ThreadProviderGoalSnapshot {
    /// It does not go on by itself.
    var needsAttention: Bool { ["blocked", "usage_limited", "budget_limited"].contains(status) }
}

/// Which finished goals the person has seen: one shows until the next message after it.
@MainActor
final class ThreadFinishedGoals {
    static let shared = ThreadFinishedGoals()
    private var seenAt: [String: String] = [:]

    private static func key(_ thread: String, _ goal: ThreadProviderGoalSnapshot) -> String { "\(thread)|\(goal.objective)" }

    /// `lastMessage` is the newest message of the person.
    func note(_ goal: ThreadProviderGoalSnapshot?, thread: String, lastMessage: String?) {
        guard let goal else { return }
        let key = Self.key(thread, goal)
        if goal.status != "complete" { seenAt[key] = nil } else if seenAt[key] == nil { seenAt[key] = lastMessage ?? "" }
    }

    func shows(_ goal: ThreadProviderGoalSnapshot?, thread: String, lastMessage: String?) -> Bool {
        guard let goal, goal.status == "complete" else { return false }
        return seenAt[Self.key(thread, goal)].map { $0 == lastMessage ?? "" } ?? true
    }
}

/// The words of the line and its sheet, in every language of the app.
struct ThreadStatusCopy {
    let locale: Locale

    private func text(_ key: String, _ english: String, _ arguments: any CVarArg...) -> String {
        let format = GoatL10n.string(forKey: "thread_status_\(key)", defaultValue: english, locale: locale)
        return arguments.isEmpty ? format : String(format: format, locale: locale, arguments: arguments)
    }

    func state(of goal: ThreadProviderGoalSnapshot, isWorking: Bool) -> String {
        switch goal.status {
        case "active": isWorking ? text("goal_running", "Pursuing goal") : text("goal_set", "Goal set")
        case "paused": text("goal_paused", "Goal paused")
        case "blocked": text("goal_blocked", "Goal blocked")
        case "usage_limited": text("goal_usage", "Goal hit a usage limit")
        case "budget_limited": text("goal_budget", "Goal reached its token budget")
        case "complete": text("goal_complete", "Goal complete")
        default: goalTitle
        }
    }

    func agents(_ agents: ThreadStatusLine.Agents) -> String {
        agents.live > 0 ? text("agents_live", "Agents %1$lld/%2$lld", agents.live, agents.total) : text("agents_done", "Agents done: %lld", agents.total)
    }

    func running(_ name: String) -> String { text("task_running", "Running: %@", name) }
    func tasks(_ count: Int) -> String { text("tasks", "Tasks: %lld", count) }
    func tabs(_ count: Int) -> String {
        count == 1 ? GoatL10n.sourceText("One tab open", locale: locale) : GoatL10n.sourceText("\(count) tabs open", locale: locale)
    }
    func devices(_ count: Int) -> String {
        count == 1 ? GoatL10n.sourceText("One device open", locale: locale) : GoatL10n.sourceText("\(count) devices open", locale: locale)
    }
    func persistence(_ state: ThreadStatusLine.Persistence) -> String {
        "\(persistenceTitle): \(state == .paused ? text("paused", "Paused") : text("running", "Running"))"
    }

    static func count(_ tokens: UInt64) -> String { ThreadGoalWords.tokens(tokens) }

    func duration(_ seconds: UInt64?) -> String? {
        guard let seconds, seconds >= 60 else { return nil }
        return Duration.seconds(Int64(clamping: seconds)).formatted(.units(allowed: [.hours, .minutes], width: .narrow).locale(locale))
    }

    /// Tokens with the budget, time and checks, for the sheet.
    func usage(of goal: ThreadProviderGoalSnapshot) -> [(label: String, value: String)] {
        var rows: [(String, String)] = []
        if let used = goal.tokensUsed, used > 0 {
            rows.append((text("tokens", "Tokens"), goal.tokenBudget.map { "\(Self.count(used)) / \(Self.count($0))" } ?? Self.count(used)))
        }
        if let time = duration(goal.timeUsedSeconds) { rows.append((text("time", "Time"), time)) }
        if let checks = goal.checks, checks > 0 { rows.append((text("checks", "Checks"), "\(checks)")) }
        return rows
    }

    var title: String { text("title", "In progress") }
    var goalTitle: String { text("goal", "Goal") }
    var lastCheck: String { text("last_check", "Last check") }
    var agentsTitle: String { text("agents_title", "Agents") }
    var tasksTitle: String { text("tasks_title", "Background work") }
    var persistenceTitle: String { text("persistence", "Persistence mode") }
    var pause: String { text("pause", "Pause") }
    var resume: String { text("resume", "Resume") }
    var clear: String { text("clear", "Clear goal") }
    var clearQuestion: String { text("clear_question", "Clear this goal?") }
    var clearMessage: String { text("clear_message", "The agent stops pursuing it. This cannot be undone.") }
    var cancel: String { GoatL10n.string(.actionCancel, locale: locale) }
    var stop: String { text("stop", "Stop") }
    var stopping: String { text("stopping", "Stopping…") }
    var stopAgents: String { text("stop_agents", "Stop the agents") }
    var stopTasks: String { text("stop_tasks", "Stop background work") }
    var stopChoose: String { text("stop_choose", "Choose what to stop") }
    var stopsAgentsToo: String { text("stops_agents_too", "On this computer this also stops the agents.") }
    var endsWithTurn: String { text("ends_with_turn", "Belongs to the running turn. Stop in the message box ends both.") }
    var showAll: String { text("show_all", "Show all") }
    var opens: String { text("opens", "Opens the goal, the agents and the background work") }
    var stopFailed: String { text("stop_failed", "Could not stop it") }
    var close: String { text("close", "Close") }

    func stopLabel(_ stop: ThreadStatusLine.Stop) -> String {
        switch stop {
        case .agents: stopAgents
        case .tasks: stopTasks
        case .choose: stopChoose
        case .computerUse: ThreadComputerUseL10n.emergencyStop(locale)
        }
    }
}
