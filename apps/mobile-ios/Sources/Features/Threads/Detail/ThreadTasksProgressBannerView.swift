import SwiftUI

public enum ThreadFeedTaskStatus: String, Sendable, Equatable, Hashable {
    case pending, running, completed
}

public struct ThreadFeedTaskStep: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let text: String
    public let status: ThreadFeedTaskStatus
}

/// The steps of one `todo_list` item.
public struct ThreadFeedTaskList: Sendable, Equatable, Hashable {
    public let explanation: String?
    public let steps: [ThreadFeedTaskStep]

    /// Nil when no step has text (RN `mapPlanSteps`, `composerTasksPresentation.ts:50-70`).
    init?(item: [String: Any]) {
        var seen: [String: Int] = [:]
        let parsed: [ThreadFeedTaskStep] = ((item["steps"] as? [[String: Any]]) ?? []).enumerated().compactMap { index, raw in
            guard let text = (raw["text"] as? String)?.feedTrimmedNonEmpty else { return nil }
            let base = (raw["id"] as? String)?.feedTrimmedNonEmpty ?? "\(text):\(index)"
            let repeats = seen[base] ?? 0
            seen[base] = repeats + 1
            let rawStatus = ((raw["status"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let status: ThreadFeedTaskStatus = switch rawStatus {
            case "completed", "done": .completed
            case "running", "in_progress", "inprogress": .running
            default: .pending
            }
            return ThreadFeedTaskStep(id: repeats == 0 ? base : "\(base):\(repeats)", text: text, status: status)
        }
        guard !parsed.isEmpty else { return nil }
        explanation = (item["explanation"] as? String)?.feedTrimmedNonEmpty
        steps = parsed
    }
}

/// The thread's task progress above the composer (RN `deriveComposerTasksFromProjection`, `composerTasksPresentation.ts:132-213`).
public struct ThreadTasksProgressSnapshot: Sendable, Equatable {
    public let runID: String?
    public let explanation: String?
    public let steps: [ThreadFeedTaskStep]
    public let completed: Int
    /// The running step, else the next one, else the last.
    public let currentStep: String
    /// The run that wrote the list is still working.
    public let isLive: Bool

    public var total: Int { steps.count }

    /// The list to show, or nil: a settled list with every step done, and an unfinished list a later run left behind, are
    /// hidden. Claude keeps its list between runs, so for it `keepsListAcrossRuns` leaves an unfinished one up.
    public static func latest(in feed: ThreadFeedSource?, isBusy: Bool, keepsListAcrossRuns: Bool = false) -> ThreadTasksProgressSnapshot? {
        guard let feed else { return nil }
        let lists = feed.entries.compactMap { entry -> (runID: String?, list: ThreadFeedTaskList)? in
            guard case .activity(let activity) = entry, let list = activity.taskList else { return nil }
            return (activity.runID, list)
        }
        let currentRunID = feed.latestRun?.runID
        guard let chosen = lists.last(where: { currentRunID != nil && $0.runID == currentRunID }) ?? lists.last else { return nil }
        let belongsToCurrentRun = chosen.runID == nil || currentRunID == nil || chosen.runID == currentRunID
        let steps = chosen.list.steps
        let completed = steps.filter { $0.status == .completed }.count
        let isLive = isBusy && belongsToCurrentRun
        if !isLive, completed == steps.count { return nil }
        if !belongsToCurrentRun, !keepsListAcrossRuns { return nil }
        let current = steps.first { $0.status == .running } ?? steps.first { $0.status == .pending } ?? steps.last
        return ThreadTasksProgressSnapshot(
            runID: chosen.runID, explanation: chosen.list.explanation, steps: steps, completed: completed,
            currentStep: current?.text ?? "", isLive: isLive
        )
    }
}

/// One line with the current task and the count; a tap opens the checklist.
public struct ThreadTasksProgressBannerView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    private let snapshot: ThreadTasksProgressSnapshot
    @State private var isExpanded: Bool

    public init(snapshot: ThreadTasksProgressSnapshot, initiallyExpanded: Bool = false) {
        self.snapshot = snapshot
        _isExpanded = State(initialValue: initiallyExpanded)
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button(action: toggle) { summary }
                .buttonStyle(.plain)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(ThreadLiveFeedL10n.taskCount(snapshot.completed, snapshot.total)), \(snapshot.currentStep)")
                .accessibilityHint(ThreadLiveFeedL10n.togglesTasks)
                .accessibilityAddTraits(.isButton)
            if isExpanded {
                Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                ThreadFeedScrollBox(maxHeight: ThreadWorkLogMetrics.groupMaxHeight) { checklist }
                    .transition(.opacity)
            }
        }
        .background(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous).fill(palette.card.color))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.hairlineColor, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }

    private var summary: some View {
        HStack(spacing: 8) {
            Image(systemName: "checklist")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
            Text(snapshot.currentStep)
                .font(.subheadline)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: .infinity, alignment: .leading)
            Text(ThreadLiveFeedL10n.taskCount(snapshot.completed, snapshot.total))
                .font(.caption)
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize()
            ThreadDisclosureChevronView(isExpanded: isExpanded, direction: .down, size: 11, color: palette.foregroundMuted.color)
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }

    private var checklist: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let explanation = snapshot.explanation {
                Text(explanation).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            ForEach(snapshot.steps) { step in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: Self.symbol(step.status))
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(step.status == .running ? palette.foreground.color : palette.foregroundMuted.color)
                    Text(step.text)
                        .font(.subheadline)
                        .foregroundStyle(step.status == .completed ? palette.foregroundMuted.color : palette.foreground.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(step.text)
                .accessibilityValue(ThreadLiveFeedL10n.taskStatus(step.status))
            }
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private static func symbol(_ status: ThreadFeedTaskStatus) -> String {
        switch status {
        case .pending: "circle"
        case .running: "circle.dotted"
        case .completed: "checkmark.circle"
        }
    }

    private func toggle() {
        haptics?.selectionTick()
        withAnimation(ThreadWorkLogMetrics.disclosureAnimation) { isExpanded.toggle() }
    }
}
