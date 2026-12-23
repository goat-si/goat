import SwiftUI

/// One date for each second while something runs, and a single date otherwise.
struct ThreadSecondSchedule: TimelineSchedule {
    let isRunning: Bool

    func entries(from startDate: Date, mode: TimelineScheduleMode) -> Entries {
        Entries(upcoming: startDate, isRunning: isRunning)
    }

    struct Entries: Sequence, IteratorProtocol {
        fileprivate var upcoming: Date?
        fileprivate let isRunning: Bool

        mutating func next() -> Date? {
            defer { upcoming = isRunning ? upcoming?.addingTimeInterval(1) : nil }
            return upcoming
        }
    }
}

/// Draws its content again each second while `isRunning`, but only on screen and in the active app. It catches up at once when
/// it comes back.
struct ThreadSecondTicker<Content: View>: View {
    @Environment(\.scenePhase) private var scenePhase
    @State private var isOnScreen = false
    let isRunning: Bool
    @ViewBuilder let content: (Date) -> Content

    static func shouldTick(isRunning: Bool, isOnScreen: Bool, scenePhase: ScenePhase) -> Bool {
        isRunning && isOnScreen && scenePhase == .active
    }

    var body: some View {
        ZStack(alignment: .leading) {
            // Appears even when the content draws nothing yet.
            Color.clear
                .frame(width: 0, height: 0)
                .accessibilityHidden(true)
                .onAppear { isOnScreen = true }
                .onDisappear { isOnScreen = false }
            TimelineView(ThreadSecondSchedule(
                isRunning: Self.shouldTick(isRunning: isRunning, isOnScreen: isOnScreen, scenePhase: scenePhase)
            )) { context in
                content(context.date)
            }
        }
    }
}

/// The words of the work log's header rows.
enum ThreadWorkLogCopy {
    static func disclosure(isExpanded: Bool, _ locale: Locale) -> String {
        isExpanded ? GoatL10n.sourceText("Expanded", ko: "펼쳐짐", locale: locale)
            : GoatL10n.sourceText("Collapsed", ko: "접힘", locale: locale)
    }

    static func toggleHint(isExpanded: Bool, count: Int, _ locale: Locale) -> String {
        switch (isExpanded, count == 1) {
        case (true, true): GoatL10n.sourceText("Double tap to hide 1 tool call.", ko: "두 번 탭하면 도구 호출 1개를 숨깁니다.", locale: locale)
        case (false, true): GoatL10n.sourceText("Double tap to show 1 tool call.", ko: "두 번 탭하면 도구 호출 1개를 표시합니다.", locale: locale)
        case (true, false):
            GoatL10n.sourceText("Double tap to hide \(count) tool calls.", ko: "두 번 탭하면 도구 호출 \(count)개를 숨깁니다.", locale: locale)
        case (false, false):
            GoatL10n.sourceText("Double tap to show \(count) tool calls.", ko: "두 번 탭하면 도구 호출 \(count)개를 표시합니다.", locale: locale)
        }
    }

    static func lineCounts(added: Int, removed: Int, _ locale: Locale) -> String {
        added == 1
            ? GoatL10n.sourceText("1 line added, \(removed) removed", ko: "1줄 추가, \(removed)줄 삭제", locale: locale)
            : GoatL10n.sourceText("\(added) lines added, \(removed) removed", ko: "\(added)줄 추가, \(removed)줄 삭제", locale: locale)
    }

    static func toolCallFailed(_ locale: Locale) -> String {
        GoatL10n.sourceText("tool call failed", ko: "도구 호출 실패", locale: locale)
    }

    static func filesChanged(_ checkpoint: ThreadFeedCheckpoint, opensReview: Bool, _ locale: Locale) -> String {
        let files = checkpoint.fileCount, added = checkpoint.additions, removed = checkpoint.deletions
        let changes = files == 1
            ? GoatL10n.sourceText("1 file changed, \(added) additions, \(removed) deletions",
                                  ko: "파일 1개 변경, 추가 \(added)줄, 삭제 \(removed)줄", locale: locale)
            : GoatL10n.sourceText("\(files) files changed, \(added) additions, \(removed) deletions",
                                  ko: "파일 \(files)개 변경, 추가 \(added)줄, 삭제 \(removed)줄", locale: locale)
        return opensReview ? GoatL10n.sourceText("Review \(changes)", ko: "검토: \(changes)", locale: locale) : changes
    }

    static func working(for duration: String?, _ locale: Locale) -> String {
        guard let duration else { return GoatL10n.sourceText("Working", ko: "작업 중", locale: locale) }
        return GoatL10n.sourceText("Working for \(duration)", ko: "작업 중 \(duration)", locale: locale)
    }

    static func subagents(_ count: Int, _ locale: Locale) -> String {
        GoatL10n.sourceText("\(count) subagents", ko: "서브에이전트 \(count)개", locale: locale)
    }

    static func providerManaged(_ locale: Locale) -> String {
        GoatL10n.sourceText("Provider-managed agent", ko: "프로바이더가 관리하는 에이전트", locale: locale)
    }

    static func opensAgentThread(_ locale: Locale) -> String {
        GoatL10n.sourceText("Opens this agent's thread", ko: "이 에이전트의 스레드를 엽니다", locale: locale)
    }
}

/// Group header (RN `ThreadWorkGroupToggle`, `features/threads/thread-work-log.tsx:1572-1693`).
public struct ThreadWorkToggleRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.locale) private var locale
    public let model: ThreadWorkToggleModel
    public let onToggle: () -> Void
    public let onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?

    public init(model: ThreadWorkToggleModel, onToggle: @escaping () -> Void, onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?) {
        self.model = model
        self.onToggle = onToggle
        self.onOpenTurnDiff = onOpenTurnDiff
    }

    private var iconColor: Color { ThreadRNFeedStyle.footerIconSubtle(for: palette).color }
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let thought = model.thought {
                HStack(alignment: .top, spacing: ThreadWorkLogMetrics.iconGap) {
                    ThreadWorkLogGlyphView(.thought, color: iconColor)
                        .frame(width: ThreadWorkLogMetrics.iconSlot, height: ThreadWorkLogMetrics.iconSlot)
                    ThreadLiveReasoningText(liveItemID: model.liveThoughtItemID, text: thought) { text in
                        let line = model.liveThoughtItemID == nil ? text : ThreadWorkLogText.liveThought(text)
                        Text(line)
                            .font(ThreadWorkLogMetrics.labelFont)
                            .lineSpacing(GoatTypography.hangulLineSpacing(for: line, locale: effectiveLocale))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(4)
                            .truncationMode(.tail)
                            .padding(.vertical, 2)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .padding(.horizontal, 2)
                .contentShape(Rectangle())
                .onTapGesture(perform: toggle)
                .accessibilityHidden(true)
            }
            HStack(spacing: 0) {
                Button(action: toggle) {
                    HStack(spacing: ThreadWorkLogMetrics.iconGap) {
                        if model.shimmers {
                            ThreadShimmerLabel(model.summary, glyph: model.summaryKind.glyph)
                        } else {
                            ThreadWorkLogGlyphView(model.summaryKind.glyph, color: iconColor)
                                .frame(width: ThreadWorkLogMetrics.iconSlot, height: ThreadWorkLogMetrics.iconSlot)
                            Text(model.summary)
                                .font(ThreadWorkLogMetrics.labelFont)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                                .truncationMode(.tail)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            if let counts = model.lineCounts, model.checkpoint == nil {
                                ThreadLineCountsView(counts: counts)
                            }
                        }
                        ThreadDisclosureChevronView(isExpanded: model.isExpanded, direction: .down, size: 11, color: iconColor)
                    }
                    .padding(.horizontal, 2)
                    .frame(minHeight: ThreadWorkLogMetrics.expandableRowMinHeight)
                    .contentShape(Rectangle())
                }
                .buttonStyle(ThreadWorkLogRowButtonStyle())
                .accessibilityLabel(accessibilityLabel)
                .accessibilityValue(ThreadWorkLogCopy.disclosure(isExpanded: model.isExpanded, effectiveLocale))
                .accessibilityHint(ThreadWorkLogCopy.toggleHint(isExpanded: model.isExpanded, count: model.itemCount, effectiveLocale))
                if let checkpoint = model.checkpoint {
                    ThreadTurnDiffStatView(checkpoint: checkpoint, onOpen: onOpenTurnDiff)
                }
            }
        }
    }

    private var accessibilityLabel: String {
        var label = model.summary
        if let counts = model.lineCounts {
            label += ", " + ThreadWorkLogCopy.lineCounts(added: counts.additions, removed: counts.deletions, effectiveLocale)
        }
        if model.hasFailure { label += ", " + ThreadWorkLogCopy.toolCallFailed(effectiveLocale) }
        if let thought = model.thought { label = "\(thought) \(label)" }
        return label
    }

    private func toggle() {
        haptics?.selectionTick()
        withAnimation(ThreadWorkLogMetrics.disclosureAnimation) { onToggle() }
    }
}

struct ThreadWorkLogRowButtonStyle: ButtonStyle {
    @Environment(\.goatPalette) private var palette

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(configuration.isPressed ? palette.rowSelected.color : Color.clear)
            )
    }
}

/// "+N −N ›" that opens the turn's review (RN `TurnDiffStat`, `features/threads/TurnDiffStat.tsx:8-32`).
public struct ThreadTurnDiffStatView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let checkpoint: ThreadFeedCheckpoint
    public let onOpen: ((ThreadFeedCheckpoint) -> Void)?

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if let onOpen {
            Button {
                onOpen(checkpoint)
            } label: {
                stat(showsChevron: true)
            }
            .buttonStyle(ThreadWorkLogRowButtonStyle())
            .fixedSize()
            .accessibilityLabel(ThreadWorkLogCopy.filesChanged(checkpoint, opensReview: true, effectiveLocale))
        } else {
            // No review screen can open, so the stat only informs: no chevron, no tap.
            stat(showsChevron: false)
                .fixedSize()
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(ThreadWorkLogCopy.filesChanged(checkpoint, opensReview: false, effectiveLocale))
        }
    }

    private func stat(showsChevron: Bool) -> some View {
        HStack(spacing: 8) {
            Text("+\(checkpoint.additions)").foregroundStyle(palette.diffAddForeground.color)
            Text("\u{2212}\(checkpoint.deletions)").foregroundStyle(palette.diffRemoveForeground.color)
            if showsChevron {
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .accessibilityHidden(true)
            }
        }
        .goatFont(.workLog, tabularDigits: true)
        .fontWeight(.medium)
        .padding(.horizontal, 8)
        .frame(minHeight: ThreadWorkLogMetrics.expandableRowMinHeight)
        .contentShape(Rectangle())
    }
}

/// Turn fold row (RN `RunFoldButton` and `RunFoldWorking`, `renderFeedEntry.tsx:69-103`).
public struct ThreadRunFoldRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.locale) private var locale
    public let model: ThreadRunFoldModel
    public let onToggle: () -> Void
    public let onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    public init(model: ThreadRunFoldModel, onToggle: @escaping () -> Void, onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?) {
        self.model = model
        self.onToggle = onToggle
        self.onOpenTurnDiff = onOpenTurnDiff
    }

    public var body: some View {
        HStack(spacing: 0) {
            if model.isWorking {
                workingLabel
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .frame(minHeight: ThreadWorkLogMetrics.turnFoldHeight)
            } else {
                Button {
                    haptics?.selectionTick()
                    withAnimation(ThreadWorkLogMetrics.disclosureAnimation) { onToggle() }
                } label: {
                    HStack(spacing: 8) {
                        Text(model.label)
                            .font(ThreadWorkLogMetrics.labelFont.weight(.medium))
                            .monospacedDigit()
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                        ThreadDisclosureChevronView(
                            isExpanded: model.isExpanded,
                            direction: .right,
                            size: 15,
                            color: ThreadRNFeedStyle.footerIconSubtle(for: palette).color
                        )
                        Spacer(minLength: 0)
                    }
                    .frame(minHeight: ThreadWorkLogMetrics.turnFoldHeight)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(model.label)
                .accessibilityValue(ThreadWorkLogCopy.disclosure(isExpanded: model.isExpanded, effectiveLocale))
            }
            if let checkpoint = model.checkpoint {
                ThreadTurnDiffStatView(checkpoint: checkpoint, onOpen: onOpenTurnDiff)
            }
        }
        .padding(.horizontal, 8)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(ThreadRNFeedStyle.subtleBorder(for: palette).color)
                .frame(height: GoatTokens.Layout.borderWidth)
        }
        .padding(.bottom, ThreadWorkLogMetrics.blockBottomMargin)
    }

    /// "Working for 12s", ticking once a second (`RunFoldWorking.tsx:6-25`).
    @ViewBuilder
    private var workingLabel: some View {
        if let since = model.workingSince {
            ThreadSecondTicker(isRunning: true) { now in
                Text(ThreadWorkLogCopy.working(for: ThreadWorkLogText.formatDuration(from: since, to: now), effectiveLocale))
                    .font(ThreadWorkLogMetrics.labelFont.weight(.medium))
                    .monospacedDigit()
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
        } else {
            Text(ThreadWorkLogCopy.working(for: nil, effectiveLocale))
                .font(ThreadWorkLogMetrics.labelFont.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }
}

/// "Thinking" placeholder while the turn works (RN `ThreadThinkingRow`, `thread-work-log.tsx:1699-1721`).
public struct ThreadThinkingRowView: View {
    public let label: String

    public var body: some View {
        ThreadShimmerLabel(label, glyph: .thought)
            .padding(.horizontal, 2)
            .frame(minHeight: ThreadWorkLogMetrics.rowMinHeight)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(label)
    }
}

/// Subagents (RN `ThreadSubagentGroup`, `features/threads/thread-subagent-group.tsx:94-235`).
public struct ThreadSubagentGroupView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.locale) private var locale
    public let model: ThreadSubagentGroupModel
    public let isExpanded: Bool
    public let onToggle: () -> Void
    public let onOpenThread: ((String) -> Void)?
    /// The recorded work of an agent that has no thread to open.
    var transcript: ((ThreadFeedSubagent) -> ThreadSubagentTranscriptModel?)? = nil
    @State private var openTranscript: ThreadSubagentTranscriptModel?

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        rows.sheet(item: $openTranscript) { ThreadSubagentTranscriptSheet(model: $0).environment(\.goatPalette, palette) }
    }

    private var rows: some View {
        VStack(alignment: .leading, spacing: 0) {
            if model.subagents.count > 1 {
                Button {
                    haptics?.selectionTick()
                    withAnimation(ThreadWorkLogMetrics.disclosureAnimation) { onToggle() }
                } label: {
                    HStack(spacing: 12) {
                        avatars
                        VStack(alignment: .leading, spacing: 2) {
                            Text(ThreadWorkLogCopy.subagents(model.subagents.count, effectiveLocale))
                                .font(GoatL10n.font(size: 14, weight: .medium, locale: effectiveLocale))
                                .tracking(GoatL10n.tracking(for: 0, locale: effectiveLocale))
                                .foregroundStyle(palette.foreground.color)
                            Text(Self.statusSummary(model.subagents.map(\.status), locale: effectiveLocale))
                                .goatFont(.workLog)
                                .foregroundStyle(summaryInk)
                        }
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        ThreadSubagentElapsedView(subagents: model.subagents)
                        Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(ThreadRNFeedStyle.footerIconSubtle(for: palette).color)
                            .accessibilityHidden(true)
                    }
                    .padding(.vertical, 8)
                    .frame(minHeight: 56)
                    .contentShape(Rectangle())
                }
                .buttonStyle(ThreadWorkLogRowButtonStyle())
                .accessibilityLabel(Self.accessibilityLabel(model.subagents, now: .now, locale: effectiveLocale))
                .accessibilityValue(ThreadWorkLogCopy.disclosure(isExpanded: isExpanded, effectiveLocale))
            }
            if model.subagents.count == 1 || isExpanded {
                VStack(spacing: 1) {
                    ForEach(model.subagents, id: \.id) { subagent in
                        ThreadSubagentRowView(
                            subagent: subagent, onOpenThread: onOpenThread,
                            onOpenTranscript: transcript.map { make in { openTranscript = make(subagent) } }
                        )
                    }
                }
                .padding(4)
                .background(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(palette.card.color.opacity(0.3))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                .padding(.bottom, ThreadWorkLogMetrics.blockBottomMargin)
            }
        }
    }

    private var summaryInk: Color {
        if model.subagents.contains(where: { $0.status.isActive }) { return palette.focus.color }
        if model.subagents.contains(where: { $0.status == .failed }) { return palette.danger.color }
        return palette.foregroundMuted.color
    }

    private var avatars: some View {
        HStack(spacing: -7) {
            ForEach(model.subagents.prefix(3), id: \.id) { subagent in
                Circle()
                    .fill(palette.card.color)
                    .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    .overlay { ThreadSubagentProviderMark(providerID: subagent.providerID, size: 15) }
                    .frame(width: 28, height: 28)
            }
            if model.subagents.count > 3 {
                Circle()
                    .fill(palette.card.color)
                    .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    .overlay(
                        Text("+\(model.subagents.count - 3)")
                            .font(.system(size: GoatTypography.minimumPointSize, weight: .semibold))
                            .monospacedDigit()
                            .foregroundStyle(palette.foregroundMuted.color)
                    )
                    .frame(width: 28, height: 28)
            }
        }
        .accessibilityHidden(true)
    }

    /// What VoiceOver reads for the collapsed or expanded header.
    static func accessibilityLabel(_ subagents: [ThreadFeedSubagent], now: Date, locale: Locale) -> String {
        [
            ThreadWorkLogCopy.subagents(subagents.count, locale),
            statusSummary(subagents.map(\.status), locale: locale).replacingOccurrences(of: " · ", with: ", "),
            ThreadSubagentElapsedView.elapsed(subagents, now: now) ?? "",
        ].filter { !$0.isEmpty }.joined(separator: ", ")
    }

    /// RN `summarizeSubagentStatuses` (`packages/client-runtime/src/state/subagentDisplay.ts:27-42`).
    public static func statusSummary(_ statuses: [ThreadFeedSubagentStatus], locale: Locale = GoatL10n.activeLocale) -> String {
        var working = 0, done = 0, failed = 0, stopped = 0, idle = 0
        for status in statuses {
            switch status {
            case .pending, .running, .waiting: working += 1
            case .completed: done += 1
            case .failed: failed += 1
            case .idle: idle += 1
            case .cancelled, .interrupted: stopped += 1
            }
        }
        var parts: [String] = []
        if working > 0 { parts.append(GoatL10n.sourceText("\(working) working", ko: "\(working)개 작업 중", locale: locale)) }
        if done > 0 { parts.append(GoatL10n.sourceText("\(done) done", ko: "\(done)개 완료", locale: locale)) }
        if failed > 0 { parts.append(GoatL10n.sourceText("\(failed) failed", ko: "\(failed)개 실패", locale: locale)) }
        if stopped > 0 { parts.append(GoatL10n.sourceText("\(stopped) stopped", ko: "\(stopped)개 중지", locale: locale)) }
        if idle > 0 { parts.append(GoatL10n.sourceText("\(idle) idle", ko: "\(idle)개 대기", locale: locale)) }
        return parts.joined(separator: " · ")
    }
}

struct ThreadSubagentRowView: View {
    @Environment(\.goatPalette) private var palette
    let subagent: ThreadFeedSubagent
    let onOpenThread: ((String) -> Void)?
    var onOpenTranscript: (() -> Void)? = nil

    var body: some View {
        ThreadSubagentRowContent(subagent: subagent, onOpenThread: onOpenThread, onOpenTranscript: onOpenTranscript)
    }

    /// The agent's latest words. A worker told to stay silent answers with a marker such as NO_REPLY, which is not one.
    static func detail(_ raw: String?) -> String? {
        guard let detail = subagentCardDetail(raw), !MobileWireFeedBridge.isNoReplySuppressed(detail) else { return nil }
        return detail
    }
}

/// Provider mark of an agent, or RN's two-people fallback when the provider is unknown (`SubagentRow.tsx:207-211`).
struct ThreadSubagentProviderMark: View {
    @Environment(\.goatPalette) private var palette
    let providerID: String?
    let size: CGFloat

    var body: some View {
        if let providerID {
            GoatProviderGlyph(provider: providerID, size: size)
                .foregroundStyle(palette.foreground.color)
        } else {
            Image(systemName: "person.2")
                .font(.system(size: size * 0.7))
                .foregroundStyle(palette.iconMuted.color)
        }
    }
}

private struct ThreadSubagentRowContent: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let subagent: ThreadFeedSubagent
    let onOpenThread: ((String) -> Void)?
    let onOpenTranscript: (() -> Void)?

    /// Only an agent without a thread has a transcript to open.
    private var opensTranscript: Bool { subagent.childThreadID == nil && onOpenTranscript != nil }
    /// The child thread a tap opens, when there is one and a thread screen can open it.
    private var openableChild: String? { onOpenThread == nil ? nil : subagent.childThreadID }
    private var displayTitle: String { formatSubagentDisplayTitle(subagent.title) }
    private var displayDetail: String? { ThreadSubagentRowView.detail(subagent.detail) }
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        Button {
            if let child = openableChild { onOpenThread?(child) } else if opensTranscript { onOpenTranscript?() }
        } label: {
            HStack(alignment: .top, spacing: 12) {
                // RN `SubagentStatusDot` (`placement="sheet"` = `h-2 w-2` = 8pt circle, `SubagentStatusDot.tsx:28`).
                Circle()
                    .fill(dotColor)
                    .frame(width: 8, height: 8)
                    .frame(height: 20)
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text(displayTitle)
                                .font(ThreadWorkLogMetrics.labelFont.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            Text("·").goatFont(.workLog).foregroundStyle(palette.foregroundMuted.color)
                            Text(subagent.statusLabel)
                                .goatFont(.workLog)
                                .fontWeight(.medium)
                                .foregroundStyle(dotColor)
                                .fixedSize()
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        ThreadSubagentElapsedView(subagents: [subagent])
                        if openableChild != nil || opensTranscript {
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(ThreadRNFeedStyle.footerIconSubtle(for: palette).color)
                                .accessibilityHidden(true)
                        }
                    }
                    if let model = subagent.modelLabel {
                        HStack(spacing: 6) {
                            ThreadSubagentProviderMark(providerID: subagent.providerID, size: 12)
                            Text(model).goatFont(.workLog).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                        }
                    }
                    if let detail = displayDetail {
                        Text(detail)
                            .goatFont(.workLog)
                            .lineSpacing(GoatTypography.hangulLineSpacing(for: detail, locale: effectiveLocale))
                            .foregroundStyle(subagent.status == .failed ? palette.danger.color : palette.foregroundMuted.color)
                            .lineLimit(3)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 12)
            .contentShape(Rectangle())
        }
        .buttonStyle(ThreadWorkLogRowButtonStyle())
        .disabled(openableChild == nil && !opensTranscript)
        .accessibilityHint(accessibilityHint)
    }

    private var accessibilityHint: String {
        if opensTranscript { return ThreadConversationL10n.agentOpens(effectiveLocale) }
        if subagent.childThreadID == nil { return ThreadWorkLogCopy.providerManaged(effectiveLocale) }
        return openableChild == nil ? "" : ThreadWorkLogCopy.opensAgentThread(effectiveLocale)
    }

    private var dotColor: Color {
        if subagent.status.isActive { return palette.focus.color }
        if subagent.status == .failed { return palette.danger.color }
        if subagent.status == .completed { return palette.statusOnline.color }
        return palette.foregroundMuted.color
    }
}

/// Elapsed time of one or more agents (RN `subagentCardElapsed`), ticking once a second while any works.
struct ThreadSubagentElapsedView: View {
    @Environment(\.goatPalette) private var palette
    let subagents: [ThreadFeedSubagent]

    var body: some View {
        let isActive = subagents.contains { $0.status.isActive }
        // A finished agent without a time takes no room in the row.
        if isActive || Self.elapsed(subagents, now: .now) != nil {
            ThreadSecondTicker(isRunning: isActive) { label(now: $0) }
        }
    }

    @ViewBuilder
    private func label(now: Date) -> some View {
        if let text = Self.elapsed(subagents, now: now) {
            Text(text).goatFont(.workLog, tabularDigits: true).foregroundStyle(palette.foregroundMuted.color)
        }
    }

    static func elapsed(_ subagents: [ThreadFeedSubagent], now: Date) -> String? {
        let starts = subagents.compactMap(\.startedAt)
        guard let start = starts.min() else { return nil }
        let live = subagents.contains { $0.status.isActive }
        if !live, subagents.contains(where: { $0.completedAt == nil }) { return nil }
        let end = live ? now : (subagents.compactMap(\.completedAt).max() ?? now)
        let duration = end.timeIntervalSince(start)
        return duration > 0 ? ThreadWorkLogText.formatDuration(milliseconds: duration * 1_000) : nil
    }
}

/// An opened group's rows in a box at most 256pt tall that scrolls on its own, with 12pt edge fades shown only
/// when there is more to scroll (RN `ThreadWorkGroupList`, `thread-work-log.tsx:654-872`).
struct ThreadWorkGroupDetailList<Content: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    let groupID: String
    let initialOffset: CGFloat
    let onSaveOffset: (CGFloat) -> Void
    @ViewBuilder let content: () -> Content
    @State private var fadeState = EdgeFadeState()
    @State private var position = ScrollPosition(edge: .top)

    /// Coarse quantized edge-fade state (0 = hidden, 1 = partial, 2 = full) so steady 120Hz scrolling
    /// inside an expanded work-log group triggers ZERO SwiftUI view body re-evaluations.
    struct EdgeFadeState: Equatable {
        var topBucket: UInt8 = 0
        var bottomBucket: UInt8 = 0

        static func from(offset: CGFloat, contentHeight: CGFloat, viewportHeight: CGFloat) -> Self {
            let fadeHeight = ThreadWorkLogMetrics.groupEdgeFadeHeight
            let top = bucket(distance: max(0, offset), fadeHeight: fadeHeight)
            let bottomDistance = max(0, contentHeight - viewportHeight - offset)
            let bottom = bucket(distance: bottomDistance, fadeHeight: fadeHeight)
            return Self(topBucket: top, bottomBucket: bottom)
        }

        private static func bucket(distance: CGFloat, fadeHeight: CGFloat) -> UInt8 {
            if distance <= 0.5 { return 0 }
            if distance < fadeHeight { return 1 }
            return 2
        }

        static func opacity(forBucket bucket: UInt8) -> CGFloat {
            switch bucket {
            case 0: return 0
            case 1: return 0.5
            default: return 1
            }
        }
    }

    private struct ScrollSnapshot: Equatable {
        let roundedOffset: Int
        let fade: EdgeFadeState
    }

    var body: some View {
        if staticRendering {
            VStack(alignment: .leading, spacing: ThreadWorkLogMetrics.rowGap) { content() }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxHeight: ThreadWorkLogMetrics.groupMaxHeight, alignment: .top)
                .clipped()
        } else {
            scrollingList
        }
    }

    private var scrollingList: some View {
        ScrollView(.vertical) {
            LazyVStack(alignment: .leading, spacing: ThreadWorkLogMetrics.rowGap) {
                content()
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .scrollPosition($position)
        .frame(maxHeight: ThreadWorkLogMetrics.groupMaxHeight)
        .fixedSize(horizontal: false, vertical: true)
        .contentMargins(.zero, for: .scrollContent)
        .onAppear {
            // An opened group comes back at the offset the reader left it (`thread-work-log.tsx:707-716`).
            if initialOffset > 0 { position.scrollTo(y: initialOffset) }
        }
        .onScrollGeometryChange(for: ScrollSnapshot.self) { geometry in
            let offset = geometry.contentOffset.y
            return ScrollSnapshot(
                roundedOffset: Int(offset.rounded()),
                fade: EdgeFadeState.from(
                    offset: offset,
                    contentHeight: geometry.contentSize.height,
                    viewportHeight: geometry.containerSize.height
                )
            )
        } action: { _, new in
            if new.fade != fadeState {
                fadeState = new.fade
            }
            onSaveOffset(CGFloat(new.roundedOffset))
        }
        .overlay(alignment: .top) { fade(down: true, opacity: EdgeFadeState.opacity(forBucket: fadeState.topBucket)) }
        .overlay(alignment: .bottom) { fade(down: false, opacity: EdgeFadeState.opacity(forBucket: fadeState.bottomBucket)) }
    }

    private func fade(down: Bool, opacity: CGFloat) -> some View {
        let canvas = ThreadRNFeedStyle.threadCanvas(for: palette).color
        return LinearGradient(
            colors: [canvas, canvas.opacity(0)],
            startPoint: down ? .top : .bottom,
            endPoint: down ? .bottom : .top
        )
        .frame(height: ThreadWorkLogMetrics.groupEdgeFadeHeight)
        .opacity(opacity)
        .allowsHitTesting(false)
    }
}

