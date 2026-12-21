import Foundation
import Observation
import SwiftUI

/// Inputs to the RN ThreadDetailScreen status derivation (807–912).
struct FloatingWorkingStatusInput {
    enum Connection { case connecting, reconnecting, offline, unsupported, error, available, connected }
    enum Stop { case stopping, unresponsive }
    struct Child { var title: String; var hasPendingApprovals: Bool }
    struct Hold { var title: String; var description: String }
    struct Background {
        struct Item: Equatable { var taskId: String; var kind: String; var label: String }
        var title: String
        var waiting: Bool
        var items: [Item]
    }
    /// floating-working-status.ts:171–208: explicit PR watches on an idle thread.
    struct PullRequestWatch {
        var host: String
        var repository: String
        var number: Int
        var automatic = false
        var dismissed = false
        var closed = false
        var checksPending = true
        var reviewRequired = false
    }

    /// connection-floating-status.ts:16–41, ThreadDetailScreen.tsx:815–823.
    var connection: Connection = .connected
    /// connection-floating-status.ts:17–18, 31–38.
    var connectionError: String?
    var environmentLabel: String?
    /// ThreadDetailScreen.tsx:821, 889–894.
    var draft = false
    /// ThreadDetailScreen.tsx:825, 858, 867, 880, 891.
    var ready = true
    /// ThreadDetailScreen.tsx:825–853.
    var runStop: Stop?
    var canForceStop = false
    var forceStopSupported = false
    var forceStopping = false
    /// ThreadDetailScreen.tsx:855–857, 892–893.
    var pendingApproval = false
    var pendingQuestion = false
    /// floating-working-status.ts:105–125, ThreadDetailScreen.tsx:858.
    var hold: Hold?
    /// ThreadDetailScreen.tsx:859–865.
    var preparing = false
    var preparingWorktree = false
    var failed = false
    /// ThreadDetailScreen.tsx:866–878; threadShell.ts:105–112.
    var children: [Child] = []
    /// floating-working-status.ts:142–156, ThreadDetailScreen.tsx:880–882.
    var piTexts: [String] = []
    /// floating-working-status.ts:229–272, 467–510: precomputed RN presentation.
    var background: Background?
    /// ThreadDetailScreen.tsx:895–897 and floating-working-status.ts:171–208.
    var pullRequests: [PullRequestWatch] = []
    var activeThreadBusy = false
    /// floating-working-status.ts:231–232, 267–269.
    var canOperateThread = true
    var stopping = false
    /// floating-working-status.ts:401–432, ThreadDetailScreen.tsx:900–909.
    var availableWidth: Double = 0
    var showScrollToEnd = false
    var agentsLabel: String?
    var queuedCount = 0
    var devicePreviewCount = 0
    var browserTabCount = 0
}

struct FloatingWorkingStatus: Equatable {
    enum Kind { case connection, stop, held, preparing, childInput, extensionStatus, background, working, compacting, goal }
    enum Action { case none, stop, forceStop, reconnect, openChild, heldDetails, piDetails, background }
    enum Placement { case capsule, composerCard }
    enum BackgroundIcon { case eye, hourglass, terminal }

    var kind: Kind
    var label: String
    var accessibilityLabel: String
    var action: Action = .none
    var actionDisabled = false
    var actionLabel: String?
    var actionAccessibilityLabel: String?
    var secondaryAction: Action = .none
    var secondaryActionDisabled = false
    var secondaryActionLabel: String?
    var secondaryActionAccessibilityLabel: String?
    var piSegment: String?
    var placement: Placement = .capsule
    var cardBackgroundItems: [FloatingWorkingStatusInput.Background.Item] = []
    var backgroundIcon: BackgroundIcon?

    static func resolve(_ input: FloatingWorkingStatusInput) -> Self? {
        let environment = input.environmentLabel ?? "Environment"
        let connectionLabel: String?
        switch input.connection {
        case .connecting, .reconnecting, .connected: connectionLabel = nil
        case .offline: connectionLabel = "You are offline"
        case .unsupported: connectionLabel = "Client not supported"
        case .available: connectionLabel = "\(environment) is not connected"
        case .error:
            if let error = input.connectionError, !error.isEmpty {
                connectionLabel = "Failed to connect to \(environment): \(error)"
            } else { connectionLabel = "Failed to connect to \(environment)" }
        }
        if let label = connectionLabel, !input.draft {
            return Self(kind: .connection, label: label, accessibilityLabel: label, action: .reconnect)
        }
        if let stop = input.runStop, input.ready {
            let unresponsive = stop == .unresponsive
            let label = unresponsive ? "Not responding to Stop" : "Stopping…"
            let force = unresponsive && input.canForceStop && input.forceStopSupported
            return Self(kind: .stop, label: label, accessibilityLabel: label,
                        action: force ? .forceStop : .none, actionDisabled: force && input.forceStopping,
                        actionLabel: force ? (input.forceStopping ? "Force stopping..." : "Force stop") : nil,
                        actionAccessibilityLabel: force ? "Force stop the agent" : nil)
        }
        if input.pendingApproval || input.pendingQuestion { return nil }
        if let hold = input.hold, input.ready {
            return Self(kind: .held, label: hold.title, accessibilityLabel: "\(hold.title). \(hold.description)", action: .heldDetails)
        }
        if input.preparing && !input.preparingWorktree {
            return Self(kind: .preparing, label: "Starting…", accessibilityLabel: "Starting…")
        }
        if input.failed { return nil }
        if let child = input.children.first, input.ready, !input.preparing {
            let approvals = input.children.filter(\.hasPendingApprovals).count
            let need = approvals == 0 ? "input" : approvals == input.children.count ? "approval" : "you"
            let label = input.children.count == 1 ? "Subagent needs \(need)" : "\(input.children.count) subagents need \(need)"
            let access = "Open \(child.hasPendingApprovals ? "approval" : "question") from \(child.title)"
            return Self(kind: .childInput, label: label, accessibilityLabel: access, action: .openChild)
        }
        let pi = input.piTexts.isEmpty ? nil : "Pi · " + input.piTexts.joined(separator: " · ")
        let base = input.ready && !input.preparing ? pi.map { Self(kind: .extensionStatus, label: $0, accessibilityLabel: $0, action: .piDetails) } : nil
        guard !input.draft, input.ready, let background = backgroundPresentation(input), !background.items.isEmpty else { return base }
        guard canFitBackground(input) else {
            if var base {
                // RN keeps the base status in the capsule and moves only the work to the card
                // (floating-working-status.ts:515-519).
                base.cardBackgroundItems = background.items
                return base
            }
            return Self(kind: .background, label: background.title, accessibilityLabel: background.title,
                        action: .background, secondaryAction: .stop,
                        secondaryActionDisabled: !input.canOperateThread || input.stopping,
                        secondaryActionLabel: input.stopping ? "Stopping..." : "Stop",
                        secondaryActionAccessibilityLabel: "Stop background work", placement: .composerCard,
                        cardBackgroundItems: background.items)
        }
        let primary = background.items.first(where: { $0.kind == "subagent" })
            ?? background.items.first(where: { $0.taskId.hasPrefix("pull-request-watch:") })
            ?? background.items[0]
        var name = primary.label
        if let match = name.range(of: #"^Watching pull request (#[0-9]+)$"#, options: [.regularExpression, .caseInsensitive]) {
            let value = String(name[match])
            if let number = value.split(separator: " ").last { name = "PR \(number)" }
        }
        let unnamed = name == primary.kind || (primary.kind == "background_task" && name == "background task")
        let prefix = background.waiting ? "Waiting" : "Running"
        let suffix = background.items.count > 1 ? " +\(background.items.count - 1)" : ""
        let label = unnamed ? background.title : "\(prefix) · \(name)\(suffix)"
        let accessibility = "\(background.title): \(background.items.map(\.label).joined(separator: ", "))"
        let icon: BackgroundIcon = primary.taskId.hasPrefix("pull-request-watch:") ? .eye : background.waiting ? .hourglass : .terminal
        return Self(kind: .background, label: label, accessibilityLabel: accessibility,
                    action: .background, secondaryAction: .stop,
                    secondaryActionDisabled: !input.canOperateThread || input.stopping,
                    secondaryActionLabel: input.stopping ? "Stopping..." : "Stop",
                    secondaryActionAccessibilityLabel: "Stop background work",
                    piSegment: pi, backgroundIcon: icon)
    }

    static func canFitBackground(_ input: FloatingWorkingStatusInput) -> Bool {
        let scroll = input.showScrollToEnd ? 76.0 : 16.0
        let stop = input.stopping ? 96.0 : 62.0
        let agents = input.agentsLabel.map { 40.0 + Double($0.utf16.count * 7) } ?? 0
        let queue = input.queuedCount > 0 ? 44.0 + ceil(Double("\(input.queuedCount) queued".utf16.count) * 6.5) : 0
        let preview = Double((input.devicePreviewCount > 0 ? 44 : 0) + (input.browserTabCount > 0 ? 44 : 0))
        let pi = input.piTexts.isEmpty ? "" : "Pi · " + input.piTexts.joined(separator: " · ")
        let extensionWidth = pi.isEmpty ? 0 : min(input.availableWidth * 0.5, 24 + ceil(Double(pi.utf16.count) * 6.5))
        return input.availableWidth - scroll - stop - agents - queue - preview - extensionWidth >= 96
    }

    /// RN floating-working-status.ts:142–156: Pi is a separate segment only beside these statuses.
    static func piExtensionForControl(status: Self?, texts: [String]) -> String? {
        guard let status, !texts.isEmpty else { return nil }
        switch status.kind {
        case .working, .compacting, .goal, .background: return "Pi · " + texts.joined(separator: " · ")
        default: return nil
        }
    }

    private static func backgroundPresentation(_ input: FloatingWorkingStatusInput) -> FloatingWorkingStatusInput.Background? {
        typealias Background = FloatingWorkingStatusInput.Background
        guard !input.activeThreadBusy else { return input.background }
        var items = input.background?.items ?? []
        var seen = Set(items.map(\.taskId))
        var waiting = input.background?.waiting ?? false
        var added = false
        for pr in input.pullRequests where !pr.automatic && !pr.dismissed && !pr.closed {
            let id = "pull-request-watch:\(pr.host.lowercased())/\(pr.repository.lowercased())#\(pr.number)"
            guard seen.insert(id).inserted else { continue }
            let suffix = pr.checksPending ? " checks" : pr.reviewRequired ? " review" : ""
            items.append(Background.Item(taskId: id, kind: "monitor", label: "PR #\(pr.number)\(suffix)"))
            waiting = waiting || pr.checksPending || pr.reviewRequired
            added = true
        }
        guard added else { return input.background }
        let order = ["subagent": 0, "command": 1, "monitor": 2, "background_task": 3]
        items = items.enumerated().sorted { left, right in
            let leftOrder = order[left.element.kind] ?? 4
            let rightOrder = order[right.element.kind] ?? 4
            return leftOrder == rightOrder ? left.offset < right.offset : leftOrder < rightOrder
        }.map(\.element)
        let title = backgroundTitle(items: items, waiting: waiting)
        return Background(title: title, waiting: waiting, items: items)
    }

    /// RN threadExecution.ts:823–840: the status title shared by background surfaces.
    static func backgroundTitle(items: [FloatingWorkingStatusInput.Background.Item], waiting: Bool) -> String {
        let prefix = waiting ? "Waiting" : "Running"
        let title: String
        if items.count == 1, let item = items.first {
            let noun = item.kind == "background_task" ? "background task" : item.kind
            title = item.label == noun ? "\(prefix) \(waiting ? "on " : "")a \(noun)" : "\(prefix) · \(item.label)"
        } else {
            var groups: [String] = []
            for kind in ["subagent", "command", "monitor", "background_task"] {
                let count = items.filter { $0.kind == kind }.count
                guard count > 0 else { continue }
                let noun = kind == "background_task" ? "background task" : kind
                groups.append("\(count) \(noun)\(count == 1 ? "" : "s")")
            }
            let joined = groups.count > 1 ? groups.dropLast().joined(separator: ", ") + " and " + groups.last! : groups.joined()
            title = "\(waiting ? "Waiting on" : "Running") \(joined)"
        }
        return title
    }

    /// RN floating-working-status.ts:129–139; threadExecution.ts:850–889.
    struct Goal {
        enum State { case active, paused, blocked, usageLimited, budgetLimited, complete }
        var objective: String
        var state: State
        var tokensUsed: Int = 0
        var tokenBudget: Int?
        var timeUsedSeconds: Int = 0
        var checks: Int = 0
    }

    /// RN turn-settle.ts:6–12 and floating-working-control.tsx:639–675.
    static func working(startedAt: Date?, now: Date, turnEnded: Bool) -> Self? {
        guard let startedAt, !turnEnded else { return nil }
        let seconds = max(0, Int(now.timeIntervalSince(startedAt).rounded(.down)))
        let duration: String
        if seconds < 60 { duration = "\(seconds)s" }
        else if seconds < 3_600 { duration = String(format: "%dm %02ds", seconds / 60, seconds % 60) }
        else {
            let hours = seconds / 3_600
            let minutes = (seconds % 3_600) / 60
            let rest = seconds % 60
            var parts = ["\(hours)h"]
            if minutes > 0 { parts.append("\(minutes)m") }
            if rest > 0 || minutes > 0 { parts.append("\(rest)s") }
            duration = parts.joined(separator: " ")
        }
        let label = "Working \(duration)"
        return Self(kind: .working, label: label, accessibilityLabel: label)
    }

    /// RN floating-working-control.tsx:401–411.
    static func compacting() -> Self {
        Self(kind: .compacting, label: "Compacting…", accessibilityLabel: "Compacting")
    }

    static func goal(_ goal: Goal, working: Bool = false) -> Self {
        let title: String
        switch goal.state {
        case .active: title = working ? "Pursuing goal" : "Goal set"
        case .paused: title = "Goal paused"
        case .blocked: title = "Goal blocked"
        case .usageLimited: title = "Goal hit a usage limit"
        case .budgetLimited: title = "Goal reached its token budget"
        case .complete: title = "Goal complete"
        }
        func tokens(_ count: Int) -> String {
            if count < 1_000 { return "\(count)" }
            if count < 999_500 { return "\(Int((Double(count) / 1_000).rounded()))k" }
            let value = String(format: "%.1f", Double(count) / 1_000_000)
            return (value.hasSuffix(".0") ? String(value.dropLast(2)) : value) + "m"
        }
        var usage: [String] = []
        if goal.tokensUsed > 0 {
            let used = tokens(goal.tokensUsed)
            usage.append(goal.tokenBudget.map { "\(used) / \(tokens($0)) tokens" } ?? "\(used) tokens")
        }
        if goal.timeUsedSeconds >= 60 {
            let hours = goal.timeUsedSeconds / 3600
            let minutes = (goal.timeUsedSeconds % 3600) / 60
            let seconds = goal.timeUsedSeconds % 60
            var parts: [String] = []
            if hours > 0 { parts.append("\(hours)h") }
            if minutes > 0 { parts.append("\(minutes)m") }
            if seconds > 0 || minutes > 0 { parts.append("\(seconds)s") }
            usage.append(parts.joined(separator: " "))
        }
        if goal.checks > 0 { usage.append("\(goal.checks) \(goal.checks == 1 ? "check" : "checks")") }
        let label = usage.isEmpty ? title : title + " · " + usage.joined(separator: " · ")
        return Self(kind: .goal, label: label, accessibilityLabel: "\(label): \(goal.objective)")
    }

    /// RN floating-working-status.ts:282–300: idle parents must also stop active children.
    struct StopTarget { var kind: String; var childThreadID: String? }
    static func backgroundStopThreadIDs(parent: String, tasks: [StopTarget], activeThreadBusy: Bool) -> [String] {
        guard !activeThreadBusy else { return [parent] }
        var seen: Set<String> = [parent]
        var children: [String] = []
        for task in tasks where task.kind == "subagent" {
            if let id = task.childThreadID, seen.insert(id).inserted { children.append(id) }
        }
        return children + [parent]
    }

    /// RN floating-working-status.ts:303–331; interrupted failures are not reported.
    struct StopOutcome {
        var label: String
        var failed: Bool
        var interrupted: Bool = false
        var detail: String?
    }
    static func backgroundStopSummary(_ outcomes: [StopOutcome]) -> String? {
        let failures = outcomes.filter { $0.failed && !$0.interrupted }
        guard !failures.isEmpty else { return nil }
        if outcomes.count <= 1 { return failures[0].detail }
        let stopped = outcomes.filter { !$0.failed }.count
        let failed = failures.map { outcome in
            let detail = outcome.detail?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return detail.isEmpty ? outcome.label : "\(outcome.label): \(detail)"
        }.joined(separator: "; ")
        return stopped > 0 ? "Stopped \(stopped) of \(outcomes.count); could not stop \(failed)" : "Could not stop \(failed)"
    }

    /// RN floating-working-status.ts:333–398; dispatches all targets concurrently.
    struct StopResult: Sendable, Equatable {
        var failed: Bool
        var interrupted = false
        var detail: String?
        var targetSummary: String?
    }
    struct NamedStopTarget: Sendable {
        var kind: String
        var childThreadID: String?
        var description: String?
    }
    static func stopBackgroundTargets(
        parent: String, tasks: [NamedStopTarget], activeThreadBusy: Bool,
        delegateChildStopToParent: Bool = false,
        interrupt: @Sendable @escaping (String) async -> StopResult
    ) async -> StopResult {
        let ids = delegateChildStopToParent ? [parent] : backgroundStopThreadIDs(
            parent: parent, tasks: tasks.map { StopTarget(kind: $0.kind, childThreadID: $0.childThreadID) },
            activeThreadBusy: activeThreadBusy
        )
        var labels = [parent: "this thread"]
        for task in tasks where task.kind == "subagent" {
            if let id = task.childThreadID {
                let name = task.description?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                labels[id] = name.isEmpty ? id : name
            }
        }
        let results = await withTaskGroup(of: (Int, StopResult).self, returning: [StopResult].self) { group in
            for (index, id) in ids.enumerated() { group.addTask { (index, await interrupt(id)) } }
            var ordered = Array<StopResult?>(repeating: nil, count: ids.count)
            for await (index, result) in group { ordered[index] = result }
            return ordered.compactMap { $0 }
        }
        let outcomes = zip(ids, results).map { id, result in
            StopOutcome(label: labels[id] ?? id, failed: result.failed,
                        interrupted: result.interrupted, detail: result.detail)
        }
        if var failure = results.first(where: { $0.failed && !$0.interrupted }) {
            if !delegateChildStopToParent { failure.targetSummary = backgroundStopSummary(outcomes) }
            return failure
        }
        return results[0]
    }

    /// Resolves the Thread Detail stop / unresponsive force-stop status from live view model state
    /// (`ThreadDetailScreen.tsx:825-853`).
    @MainActor
    static func runStopStatus(for viewModel: ThreadDetailViewModel) -> Self? {
        guard let stop = viewModel.activeRunStopState else { return nil }
        var input = FloatingWorkingStatusInput()
        input.ready = ThreadFloatingControlLogic.isBackgroundReady(viewModel.loadState)
        input.runStop = stop
        input.canForceStop = viewModel.canForceStopThread
        input.forceStopSupported = ThreadForceStopClientResolver.resolve(viewModel.client) != nil
        input.forceStopping = viewModel.isForceStoppingRun
        guard let resolved = resolve(input), resolved.kind == .stop else { return nil }
        return resolved
    }
}

// MARK: - Thread Run Stop Coordinator & Force-Stop UI (P1-D1)

/// Tracks per-`ThreadDetailViewModel` pending Stop requests, escalation to `.unresponsive`, and active
/// `force_stop` execution without adding stored properties to `ThreadDetailViewModel.swift`.
@MainActor
@Observable
public final class ThreadRunStopCoordinator {
    public static let shared = ThreadRunStopCoordinator()

    /// Grace window before an unanswered Stop escalates to `.unresponsive` and exposes Force stop.
    public var unresponsiveDelay: Duration = .seconds(5)

    private struct Record {
        weak var owner: ThreadDetailViewModel?
        var runID: String?
        var state: FloatingWorkingStatusInput.Stop
        var isForceStopping: Bool
        var generation: UInt64
        var timerTask: Task<Void, Never>?
    }

    @ObservationIgnored private var records: [ObjectIdentifier: Record] = [:]
    private var revision: UInt64 = 0

    public init() {}

    func beginStop(for viewModel: ThreadDetailViewModel, runID: String?) {
        prune()
        let key = ObjectIdentifier(viewModel)
        let nextGen = (records[key]?.generation ?? 0) &+ 1
        records[key]?.timerTask?.cancel()
        let delay = unresponsiveDelay
        let timer = Task { @MainActor [weak self, weak viewModel] in
            if delay > .zero {
                try? await Task.sleep(for: delay)
            }
            guard !Task.isCancelled, let self, let viewModel else { return }
            self.escalateIfStillStopping(for: viewModel, expectedGeneration: nextGen)
        }
        records[key] = Record(
            owner: viewModel,
            runID: runID,
            state: .stopping,
            isForceStopping: false,
            generation: nextGen,
            timerTask: timer
        )
        revision &+= 1
    }

    func markUnresponsive(for viewModel: ThreadDetailViewModel, runID: String? = nil) {
        prune()
        let key = ObjectIdentifier(viewModel)
        let nextGen = (records[key]?.generation ?? 0) &+ 1
        records[key]?.timerTask?.cancel()
        records[key] = Record(
            owner: viewModel,
            runID: runID ?? records[key]?.runID ?? viewModel.activeRunIDForStop,
            state: .unresponsive,
            isForceStopping: records[key]?.isForceStopping ?? false,
            generation: nextGen,
            timerTask: nil
        )
        revision &+= 1
    }

    func setForceStopping(_ forceStopping: Bool, for viewModel: ThreadDetailViewModel) {
        prune()
        let key = ObjectIdentifier(viewModel)
        if var existing = records[key], existing.owner === viewModel {
            existing.isForceStopping = forceStopping
            records[key] = existing
        } else if forceStopping {
            records[key] = Record(
                owner: viewModel,
                runID: viewModel.activeRunIDForStop,
                state: .unresponsive,
                isForceStopping: true,
                generation: 1,
                timerTask: nil
            )
        }
        revision &+= 1
    }

    func clear(for viewModel: ThreadDetailViewModel) {
        clear(forID: ObjectIdentifier(viewModel))
    }

    func clear(forID key: ObjectIdentifier) {
        if let existing = records.removeValue(forKey: key) {
            existing.timerTask?.cancel()
            revision &+= 1
        }
        prune()
    }

    func trackedRunID(for viewModel: ThreadDetailViewModel) -> String? {
        _ = revision
        let key = ObjectIdentifier(viewModel)
        guard let record = records[key], record.owner === viewModel else { return nil }
        return record.runID
    }

    func isForceStopping(for viewModel: ThreadDetailViewModel) -> Bool {
        _ = revision
        let key = ObjectIdentifier(viewModel)
        guard let record = records[key], record.owner === viewModel else { return false }
        return record.isForceStopping
    }

    func effectiveStopState(for viewModel: ThreadDetailViewModel) -> FloatingWorkingStatusInput.Stop? {
        _ = revision
        let key = ObjectIdentifier(viewModel)
        guard let record = records[key], record.owner === viewModel else { return nil }
        let runStillActive = viewModel.isStoppingRun || viewModel.isStreamingActive || viewModel.runState.canStop || record.isForceStopping
        guard runStillActive else { return nil }
        if !record.isForceStopping,
           let tracked = record.runID,
           let current = viewModel.activeRunIDForStop,
           !current.isEmpty,
           current != tracked {
            return nil
        }
        return record.state
    }

    private func escalateIfStillStopping(for viewModel: ThreadDetailViewModel, expectedGeneration: UInt64) {
        let key = ObjectIdentifier(viewModel)
        guard var record = records[key], record.owner === viewModel, record.generation == expectedGeneration else { return }
        let runStillActive = viewModel.isStoppingRun || viewModel.isStreamingActive || viewModel.runState.canStop
        let runChanged = record.runID.flatMap { tracked in
            viewModel.activeRunIDForStop.map { !$0.isEmpty && $0 != tracked }
        } ?? false
        if runStillActive && !runChanged {
            record.state = .unresponsive
            record.timerTask = nil
            records[key] = record
        } else {
            records.removeValue(forKey: key)
        }
        revision &+= 1
    }

    private func prune() {
        for (key, record) in records where record.owner == nil {
            record.timerTask?.cancel()
            records.removeValue(forKey: key)
        }
    }
}

/// Recessed Precision stop / unresponsive Force-stop status strip mounted in `ThreadDetailView`'s
/// pending slot above the composer (RN `ThreadDetailScreen.tsx:825-853`).
struct ThreadRunStopBannerView: View {
    private struct ForceStopConfirmTarget: Equatable {
        let runID: String?
    }

    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ThreadDetailViewModel
    @State private var pendingForceStopTarget: ForceStopConfirmTarget?

    var body: some View {
        if let status = FloatingWorkingStatus.runStopStatus(for: viewModel) {
            let isUnresponsive = viewModel.activeRunStopState == .unresponsive
            HStack(spacing: 10) {
                if isUnresponsive {
                    Image(systemName: "exclamationmark.triangle")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.warning.color)
                } else {
                    ProgressView()
                        .controlSize(.small)
                }
                Text(status.label)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Spacer(minLength: 8)
                if status.action == .forceStop, let actionLabel = status.actionLabel {
                    Button(actionLabel) {
                        // Snapshot the stuck runID at tap time so an open alert can never hit a newer run.
                        let pinnedRunID = ThreadRunStopCoordinator.shared.trackedRunID(for: viewModel)
                            ?? viewModel.activeRunIDForStop
                        pendingForceStopTarget = ForceStopConfirmTarget(runID: pinnedRunID)
                    }
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.danger.color)
                    .disabled(status.actionDisabled)
                    .opacity(status.actionDisabled ? 0.5 : 1)
                    .buttonStyle(.plain)
                    .accessibilityLabel(status.actionAccessibilityLabel ?? "Force stop the agent")
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(ThreadRNFeedStyle.cardAlt(for: palette).color)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .padding(.horizontal, 16)
            .padding(.bottom, 8)
            .threadFeedTapExcluded()
            .accessibilityElement(children: .contain)
            .alert(
                "Force stop the agent?",
                isPresented: Binding(
                    get: { pendingForceStopTarget != nil },
                    set: { if !$0 { pendingForceStopTarget = nil } }
                ),
                presenting: pendingForceStopTarget
            ) { target in
                Button("Force stop", role: .destructive) {
                    let pinned = target.runID
                    Task { _ = await viewModel.forceStopActiveRun(runID: pinned) }
                }
                Button("Cancel", role: .cancel) {}
            } message: { _ in
                Text("It has not answered Stop. Force stop ends the turn and kills the agent's processes, unless other working threads share them.")
            }
        }
    }
}

// MARK: - Session Status Sheet (`/status`, RN `ComposerStatusSheet.tsx`)

struct ThreadSessionStatusSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable var viewModel: ThreadDetailViewModel
    let chrome: ThreadChromeViewModel

    private var modelSummary: String {
        if case .loaded(let detail) = viewModel.loadState {
            let label = detail.activeModelLabel.trimmingCharacters(in: .whitespacesAndNewlines)
            if !label.isEmpty { return label }
        }
        let configured = viewModel.composerConfig.modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        return configured.isEmpty ? "Default model" : configured
    }

    private var machineSummary: String {
        let baseName: String = {
            if case .loaded(let detail) = viewModel.loadState, !detail.summary.machineName.isEmpty {
                return detail.summary.machineName
            }
            return viewModel.machineID ?? "Connected host"
        }()
        if viewModel.isMachineOffline || viewModel.connection.phase == .offline || viewModel.connection.phase == .refused {
            return "\(baseName) (offline)"
        }
        if viewModel.connection.phase == .connecting || viewModel.connection.phase == .reconnecting {
            return "\(baseName) (reconnecting…)"
        }
        return baseName
    }

    private var workspaceSummary: String {
        let branch = chrome.snapshot.gitStatus?.refName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let root: String = {
            if case .loaded(let detail) = viewModel.loadState {
                if let workspaceRoot = detail.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines), !workspaceRoot.isEmpty {
                    return workspaceRoot
                }
                if let label = detail.summary.projectLabel?.trimmingCharacters(in: .whitespacesAndNewlines), !label.isEmpty {
                    return label
                }
            }
            return ""
        }()
        if !branch.isEmpty && !root.isEmpty { return "\(branch) · \(root)" }
        if !branch.isEmpty { return branch }
        if !root.isEmpty { return root }
        return "No workspace"
    }

    private var runSummary: String {
        if viewModel.isStreamingActive || viewModel.runState.phase == .running {
            return "Working"
        }
        if viewModel.runState.canResume {
            return "Paused (resumable)"
        }
        let count = viewModel.messages.count
        return count == 1 ? "Idle · 1 message" : "Idle · \(count) messages"
    }

    var body: some View {
        NavigationStack {
            List {
                statusRow(title: "Model", value: modelSummary)
                statusRow(title: "Machine", value: machineSummary)
                statusRow(title: "Workspace", value: workspaceSummary)
                statusRow(title: "Session", value: runSummary)
            }
            .navigationTitle("Session status")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .presentationDetents([.medium])
        .presentationDragIndicator(.visible)
    }

    private func statusRow(title: String, value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
            Text(value)
                .font(.system(size: 15, weight: .regular))
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
        }
        .padding(.vertical, 2)
    }
}

/// Lifecycle modifier synchronizing slash-command intercept handlers (without retaining `ThreadDetailView`)
/// and clearing `ThreadRunStopCoordinator` on run completion, split-view thread swap, or disappear.
struct ThreadSlashAndStopLifecycleModifier: ViewModifier {
    let viewModel: ThreadDetailViewModel
    let chrome: ThreadChromeViewModel
    let hasBoard: Bool
    let canOpenUsage: Bool
    let navigator: GoatNavigator?
    @Binding var isSessionStatusSheetPresented: Bool

    private var isRunActive: Bool {
        viewModel.isStreamingActive || viewModel.runState.canStop || viewModel.isStoppingRun
    }

    private func syncHandlers() {
        let statusBinding = $isSessionStatusSheetPresented
        viewModel.configureSlashInterceptHandlers(
            ComposerSlashInterceptHandlers(
                boardOffered: hasBoard,
                usageLimitsOffered: canOpenUsage,
                onOpenStatus: { statusBinding.wrappedValue = true },
                onOpenBoard: hasBoard ? { [weak chrome] in
                    chrome?.perform(.openBoard, destinations: .none, messages: [])
                } : nil,
                onOpenUsageLimits: canOpenUsage ? { [weak navigator] in
                    guard let navigator, let route = GoatRoute.settingsPageRoute(.settingsUsage) else { return false }
                    navigator.navigate(route)
                    return true
                } : nil
            )
        )
    }

    func body(content: Content) -> some View {
        content
            .onAppear { syncHandlers() }
            .onChange(of: ObjectIdentifier(viewModel)) { oldID, _ in
                ThreadSlashInterceptRegistry.shared.remove(forID: oldID)
                ThreadRunStopCoordinator.shared.clear(forID: oldID)
                syncHandlers()
            }
            .onChange(of: hasBoard) { _, _ in syncHandlers() }
            .onChange(of: canOpenUsage) { _, _ in syncHandlers() }
            .onChange(of: viewModel.isDetailLoaded) { _, _ in syncHandlers() }
            .onChange(of: isRunActive) { _, active in
                if !active { ThreadRunStopCoordinator.shared.clear(for: viewModel) }
            }
            .onDisappear {
                viewModel.clearSlashInterceptHandlers()
                ThreadRunStopCoordinator.shared.clear(for: viewModel)
            }
    }
}
