import SwiftUI

/// RN `STATUS_LABEL_BY_STATUS` (`thread-list-v2-row-meta.tsx:23-66`): the word, icon and tone for each host status.
/// Needs-you states share the focus signal, running work stays muted ink, and ready shows no word (`INV-08`).
public struct ThreadRowStatusPresentation: Sendable, Equatable {
    public enum Tone: Sendable, Equatable {
        case warning
        case focus
        case muted
        case danger
    }

    public let label: String
    public let systemImage: String
    public let tone: Tone
    /// RN draws Working with a small spinner in place of its icon.
    public let showsSpinner: Bool

    public init(label: String, systemImage: String, tone: Tone, showsSpinner: Bool = false) {
        self.label = label
        self.systemImage = systemImage
        self.tone = tone
        self.showsSpinner = showsSpinner
    }

    public static func presentation(
        for status: ThreadListStatus, locale: Locale = GoatL10n.activeLocale
    ) -> ThreadRowStatusPresentation? {
        func word(_ english: GoatL10nSourceText, _ korean: String) -> String {
            GoatL10n.sourceText(english, ko: korean, locale: locale)
        }
        switch status {
        case .approval: return .init(label: word("Approval", "승인"), systemImage: "exclamationmark.shield", tone: .warning)
        case .input: return .init(label: word("Input", "입력"), systemImage: "questionmark.bubble", tone: .focus)
        case .request: return .init(label: word("Request", "요청"), systemImage: "person.crop.circle", tone: .focus)
        case .working: return .init(label: word("Working", "작업 중"), systemImage: "circle.dashed", tone: .muted, showsSpinner: true)
        case .waiting: return .init(label: word("Waiting", "기다리는 중"), systemImage: "circle.dashed.inset.filled", tone: .muted)
        case .failed: return .init(label: word("Failed", "실패"), systemImage: "exclamationmark.circle", tone: .danger)
        case .limited: return .init(label: word("Limited", "제한됨"), systemImage: "exclamationmark.circle", tone: .warning)
        case .ready: return nil
        }
    }

    public static func offlinePresentation(locale: Locale = GoatL10n.activeLocale) -> ThreadRowStatusPresentation {
        .init(
            label: GoatL10n.sourceText("Offline", ko: "오프라인", locale: locale),
            systemImage: "wifi.slash",
            tone: .muted,
            showsSpinner: false
        )
    }

    func color(_ palette: GoatColorPalette) -> Color {
        switch tone {
        case .warning: return palette.warning.color
        case .focus: return palette.focus.color
        case .muted: return palette.foregroundMuted.color
        case .danger: return palette.danger.color
        }
    }
}

/// The words of a thread row beside its status.
enum ThreadRowCopy {
    static func pinned(_ locale: Locale) -> String { GoatL10n.sourceText("Pinned", ko: "고정됨", locale: locale) }
    static func snooze(_ locale: Locale) -> String { GoatL10n.sourceText("Snooze", ko: "다시 알림", locale: locale) }
    static func snoozeUntil(_ locale: Locale) -> String { GoatL10n.sourceText("Snooze until", ko: "다시 알림 기한", locale: locale) }
    static func chooseSnooze(_ title: String, _ locale: Locale) -> String {
        GoatL10n.sourceText("Choose when to snooze \(title)", ko: "\(title) 다시 알림 시간 선택", locale: locale)
    }
    static func woke(_ locale: Locale) -> String { GoatL10n.sourceText("Woke", ko: "깨어남", locale: locale) }
    static func dismissWoke(_ locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Dismiss Woke notification", ko: "깨어남 알림 닫기", locale: locale)
    }

    /// The swipe action's name inside a sentence.
    private static func swipeWord(_ swipe: ThreadRowSwipeAction, _ locale: Locale) -> String {
        switch swipe.action {
        case .settle: GoatL10n.sourceText("settle", ko: "정리", locale: locale)
        case .unsettle: GoatL10n.sourceText("un-settle", ko: "정리 해제", locale: locale)
        case .archive: GoatL10n.sourceText("archive", ko: "보관", locale: locale)
        case .unsnooze: GoatL10n.sourceText("wake", ko: "깨우기", locale: locale)
        case .stop: GoatL10n.sourceText("stop", ko: "중지", locale: locale)
        case .markRead: GoatL10n.sourceText("read", ko: "읽음 표시", locale: locale)
        default: swipe.label.lowercased()
        }
    }

    /// RN `swipeAccessibilityHint` (`thread-list-v2-items.tsx:970-977`).
    static func hint(swipeAction: ThreadRowSwipeAction?, canSnooze: Bool, _ locale: Locale) -> String {
        guard let swipeAction else {
            return canSnooze
                ? GoatL10n.sourceText("Opens the thread. Swipe left for snooze actions.",
                                      ko: "스레드를 엽니다. 왼쪽으로 밀면 다시 알림 동작이 나옵니다.", locale: locale)
                : GoatL10n.sourceText("Opens the thread", ko: "스레드를 엽니다", locale: locale)
        }
        let action = swipeWord(swipeAction, locale)
        return canSnooze
            ? GoatL10n.sourceText("Opens the thread. Swipe left for \(action) and snooze actions.",
                                  ko: "스레드를 엽니다. 왼쪽으로 밀면 \(action) 및 다시 알림 동작이 나옵니다.", locale: locale)
            : GoatL10n.sourceText("Opens the thread. Swipe left to \(action).",
                                  ko: "스레드를 엽니다. 왼쪽으로 밀면 \(action) 동작이 나옵니다.", locale: locale)
    }
}

/// RN's row mark (`thread-list-v2-items.tsx:1045-1081`): the thread's provider, or nothing when it is unknown.
enum ThreadRowLeadingMark {
    static func providerID(for thread: ThreadSummary) -> String? {
        guard let provider = thread.providerID, !provider.isEmpty else { return nil }
        return provider
    }
}

/// RN `shouldRecedeThreadRow` (`thread-row-emphasis.ts:3-8`): unselected running/waiting rows recede to 0.55
/// opacity and regular title weight so actionable Input/Approval/unread rows stand out.
public enum ThreadRowEmphasis {
    public static func shouldRecede(status: ThreadListStatus, selected: Bool) -> Bool {
        !selected && (status == .working || status == .waiting)
    }
}

/// Fail-closed host reachability for a thread row so offline/unknown hosts never spin "Working".
public enum ThreadRowMachineReachability: Sendable, Equatable {
    case online
    case connectingOrUnknown
    case offline
}

/// RN `ThreadListV2Row`: a card row (title, status or time, origin line) or a slim settled/snoozed row,
/// with RN's left swipe (`swipeActions`) and long-press menu (`contextMenu`).
struct ThreadRowView: View, Equatable {
    @Environment(\.goatPalette) var palette
    @Environment(\.threadRowSlots) private var rowSlots
    @Environment(\.locale) private var locale
    @Environment(\.workspaceTabActive) private var isTabActive
    @Environment(\.scenePhase) private var scenePhase
    @State private var visibilityState = ThreadRowVisibilityState()
    let row: ThreadListRowModel

    static func shouldAnimateRelativeTime(
        isTabActive: Bool,
        scenePhase: ScenePhase,
        isRowVisible: Bool = true
    ) -> Bool {
        ThreadRowTickGate.shouldTick(
            isTabActive: isTabActive,
            scenePhase: scenePhase,
            isRowVisible: isRowVisible
        )
    }

    /// Nobody knows whether the thread of a machine that is away still works, so its row does not look busy.
    static func turnsSpinner(_ status: ThreadRowStatusPresentation, isMachineOnline: Bool, ticks: Bool) -> Bool {
        status.showsSpinner && isMachineOnline && ticks
    }

    /// Fail-closed host reachability: only an explicitly online/degraded match counts as `.online`.
    /// Empty catalogs (cold start) map to `.connectingOrUnknown` (no spinner, no premature "Offline" flash);
    /// missing IDs against a populated catalog map to `.offline`.
    static func machineReachability(_ id: String?, in machines: [MachineSummary]) -> ThreadRowMachineReachability {
        guard !machines.isEmpty else { return .connectingOrUnknown }
        guard let id, !id.isEmpty, let match = machines.first(where: { $0.id == id }) else {
            return .offline
        }
        if match.status.countsAsOnline { return .online }
        if match.status == .connecting { return .connectingOrUnknown }
        return .offline
    }

    /// Fail-closed: only a machine explicitly known to be online/degraded returns `true`.
    static func isMachineOnline(_ id: String?, in machines: [MachineSummary]) -> Bool {
        machineReachability(id, in: machines) == .online
    }

    private var shouldTick: Bool {
        Self.shouldAnimateRelativeTime(
            isTabActive: isTabActive,
            scenePhase: scenePhase,
            isRowVisible: visibilityState.isVisible
        )
    }
    let swipe: ThreadRowSwipe
    let menu: [ThreadRowMenuEntry]
    let showsPreview: Bool
    let snoozeWakeLabel: String?
    /// RN's pull request badge, present only when its route can open (P6G4-12).
    var pullRequest: ThreadRowPullRequest?
    var onOpenPullRequest: (GoatRoute) -> Void = { _ in }
    /// RN shows the paired machine's label only when more than one machine is connected.
    var showsMachineLabel = true
    /// False while the row's machine is away. The row keeps its last status, and nothing in it turns.
    var isMachineOnline = true
    /// Optional tri-state host reachability; falls back to `isMachineOnline` when omitted.
    var machineReachability: ThreadRowMachineReachability? = nil

    private var effectiveReachability: ThreadRowMachineReachability {
        machineReachability ?? (isMachineOnline ? .online : .offline)
    }
    /// The row can mark its wake read (the Woke label's dismiss action).
    var canDismissWoke = false
    /// Open beside the list: filled, and never receding (RN `shouldRecedeThreadRow`).
    var isSelected = false
    /// Phone card rows carry RN's `ml-5 h-px bg-border-subtle` trailing divider (`thread-list-v2-items.tsx:1300-1302`).
    var showsTrailingDivider = true
    let onOpen: () -> Void
    let onAction: (ThreadRowAction) -> Void

    nonisolated static func == (lhs: ThreadRowView, rhs: ThreadRowView) -> Bool {
        // OPT-19 P2 (`threadListV2ListItems.ts:145-149`): expanded launch child rows (depth > 0) own
        // their visibility-gated snooze wake clock, so minute-only snoozeWakeLabel drift never forces
        // offscreen child re-renders.
        let snoozeLabelMatches = (lhs.row.depth > 0 && rhs.row.depth > 0) || lhs.snoozeWakeLabel == rhs.snoozeWakeLabel
        return lhs.row == rhs.row
            && lhs.swipe == rhs.swipe
            && lhs.menu == rhs.menu
            && lhs.showsPreview == rhs.showsPreview
            && snoozeLabelMatches
            && lhs.pullRequest?.badge == rhs.pullRequest?.badge
            && lhs.pullRequest?.route == rhs.pullRequest?.route
            && lhs.showsMachineLabel == rhs.showsMachineLabel
            && lhs.isMachineOnline == rhs.isMachineOnline
            && lhs.machineReachability == rhs.machineReachability
            && lhs.canDismissWoke == rhs.canDismissWoke
            && lhs.isSelected == rhs.isSelected
            && lhs.showsTrailingDivider == rhs.showsTrailingDivider
    }

    var thread: ThreadSummary { row.thread }
    /// A slim row has one line, so there is nothing to arrange.
    private var slots: ThreadRowSlots? { isSlim ? nil : rowSlots }
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    /// The thread's latest words, or nil when there are none. A worker told to stay silent answers with a marker such as
    /// NO_REPLY, which is not one.
    nonisolated static func previewLine(_ thread: ThreadSummary) -> String? {
        let text = InlineMarkScanner.strip(thread.previewText, isExcerpt: true)
        return text.isEmpty || MobileWireFeedBridge.isNoReplySuppressed(text) ? nil : text
    }

    private var isSlim: Bool { row.variant == .slim }
    private var isReceded: Bool {
        !isSlim && ThreadRowEmphasis.shouldRecede(status: ThreadRowTrailing.effectiveStatus(row), selected: isSelected)
    }

    var body: some View {
        // The row opens on tap and is not a Button, so the pull request badge's Button is a sibling target, never
        // nested in the row's (pass 10 P10T2-02).
        let clampedDepth = min(max(row.depth, 0), LaunchFoldConstants.maxIndent)
        let indentWidth = CGFloat(clampedDepth * LaunchFoldConstants.indent)
        return VStack(spacing: 0) {
            HStack(alignment: .center, spacing: 0) {
                VStack(alignment: .leading, spacing: isSlim ? 0 : 4) {
                    if let slots { slottedLines(slots) } else { titleLine }
                    if !isSlim, slots == nil {
                        let meta = ThreadRowOrigin.meta(for: thread, remoteMachineName: row.lifecycle.remoteMachineName,
                                                        showsMachine: showsMachineLabel)
                        HStack(spacing: 6) {
                            // RN `ProjectFavicon` default folder mark (`ProjectFavicon.tsx:177-184`, `thread-list-v2-items.tsx:988-1002`),
                            // aligned flush with the row's leading edge directly below the provider icon.
                            if !meta.origin.isEmpty {
                                Image(systemName: "folder.fill")
                                    .font(.system(size: 13))
                                    .foregroundStyle(palette.iconMuted.color)
                                    .frame(width: 15, height: 15)
                                    .accessibilityHidden(true)
                            }
                            // RN: the origin is flex-1, so the badge and the machine label sit at the trailing edge.
                            Text(meta.origin)
                                .font(.footnote)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                                .frame(minWidth: 56, maxWidth: .infinity, alignment: .leading)
                            if row.lifecycle.autoReviewActive {
                                ThreadAutoReviewBadgeView(active: true)
                            }
                            if let pullRequest {
                                pullRequestBadge(pullRequest)
                            }
                            if !meta.environment.isEmpty {
                                Text(meta.environment)
                                    .font(.footnote)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(1)
                                    .frame(maxWidth: 108, alignment: .trailing)
                            }
                        }
                    }
                    if !isSlim {
                        if showsPreview, let preview = Self.previewLine(thread) {
                            Text(preview)
                                .font(.footnote)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                        }
                    } else if showsPreview, let preview = Self.previewLine(thread) {
                        // Settled/snoozed FTS search hits render as `.slim`; keep match snippet visible while searching.
                        Text(preview)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .padding(.top, 2)
                    }
                }
                .opacity(isReceded ? 0.55 : 1.0)
                .padding(.leading, 20 + indentWidth)
                .padding(.trailing, 20)
                .padding(.vertical, isSlim ? 9 : (row.hasLaunchGroup ? 9 : 11))
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            }

            if !isSlim && showsTrailingDivider && !row.hasLaunchGroup {
                Rectangle()
                    .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                    .frame(height: GoatTokens.Layout.hairlineWidth)
                    .padding(.leading, 20 + indentWidth)
            }
        }
        .background {
            if isSelected {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(palette.rowSelected.color)
                    .padding(.horizontal, 8)
            }
        }
        .contentShape(Rectangle())
        .background {
            ThreadRowVisibilityProbe(rowKey: row.id, state: $visibilityState)
                .id(row.id)
        }
        .onTapGesture(perform: onOpen)
        // RN keeps the row one accessible element and offers the badge as the row's openPullRequests action, because
        // VoiceOver cannot focus buttons inside the accessible row (thread-list-v2-items.tsx:588-595,1286-1297).
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityHint(accessibilityHint)
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
        .accessibilityAction(.default) { onOpen() }
        .threadRowPullRequestAction(pullRequest, open: onOpenPullRequest)
        .threadRowDismissWokeAction(canDismissWoke && ThreadRowTrailing.showsWoke(row) && !isSlim) { onAction(.dismissWoke) }
        .contextMenu { ThreadRowMenuContent(entries: ThreadRowActionResolver.layoutMenu(menu, nested: true, locale: effectiveLocale), onAction: onAction) }
        .swipeActions(edge: .trailing, allowsFullSwipe: swipe.primary != nil) {
            if let primary = swipe.primary {
                // No destructive role: SwiftUI takes the row away the moment such a button fires, while Stop first asks
                // in a dialog and the thread stays listed. The tint keeps the red.
                Button {
                    onAction(primary.action)
                } label: {
                    Label(primary.label, systemImage: primary.systemImage)
                }
                .tint(primary.destructive ? palette.danger.color : Self.swipeTint(palette, primary: true))
                .accessibilityLabel(primary.accessibilityLabel)
            }
            if let snooze = swipe.snooze {
                Menu {
                    Section(ThreadRowCopy.snoozeUntil(effectiveLocale)) { ThreadRowMenuContent(entries: snooze, onAction: onAction) }
                } label: {
                    Label(ThreadRowCopy.snooze(effectiveLocale), systemImage: "clock")
                }
                .tint(Self.swipeTint(palette, primary: false))
                .accessibilityLabel(ThreadRowCopy.chooseSnooze(GoatThreadTitle.display(thread.title), effectiveLocale))
            }
        }
    }

    /// System swipe labels are always white, so Dark uses the dark grey surfaces instead of RN's light
    /// primary circle with dark ink (listed under native look deviations).
    static func swipeTint(_ palette: GoatColorPalette, primary: Bool) -> Color {
        if RNWorkspaceSurfaces.isDark(palette) {
            return primary ? palette.border.color : palette.groupedCard.color
        }
        return primary ? palette.primary.color : palette.foregroundMuted.color
    }

    var title: some View {
        Text(GoatThreadTitle.display(thread.title))
            .font(isSlim ? .subheadline : .body)
            .fontWeight(isReceded ? .regular : (isUnread ? .semibold : (isSlim ? .regular : .medium)))
            .foregroundStyle(isSlim ? palette.foregroundMuted.color : palette.foreground.color)
    }

    private var titleLine: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            leadingMark
            title
                .lineLimit(1)
                .layoutPriority(1)
            Spacer(minLength: 8)
            trailing
                .fixedSize(horizontal: true, vertical: false)
        }
    }

    @ViewBuilder
    var trailing: some View {
        HStack(spacing: 6) {
            if ThreadRowTrailing.showsQueuedIcon(row) {
                // RN `QueuedMessageIcon` (`queued-message-icon.tsx`); the row label already says it.
                Image(systemName: "tray.and.arrow.up")
                    .font(.caption2)
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            if row.pinned {
                Image(systemName: "pin")
                    .font(.caption)
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityLabel(ThreadRowCopy.pinned(effectiveLocale))
            }
            switch ThreadRowTrailing.resolve(
                row,
                snoozeWakeLabel: resolvedSnoozeWakeLabel,
                canDismissWoke: canDismissWoke,
                machineReachability: effectiveReachability,
                locale: effectiveLocale
            ) {
            case .wake(let label):
                if let until = row.lifecycle.snoozedUntil, shouldTick {
                    TimelineView(ThreadSnoozeWakeSchedule(until: until)) { context in
                        Text(GoatMobileiOSCore.snoozeWakeLabel(until: until, now: context.date, calendar: .current))
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                    }
                } else {
                    Text(label)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
            case .woke(let dismissible):
                wokeLabel(dismissible: dismissible)
            case .status(let status):
                HStack(spacing: 4) {
                    Text(status.label)
                        .font(.footnote.weight(.bold))
                    if Self.turnsSpinner(status, isMachineOnline: effectiveReachability == .online, ticks: shouldTick) {
                        // RN scales the 20 pt indicator to the 13 pt status icons (`thread-list-v2-row-meta.tsx:68-70`).
                        // The hidden icon keeps the row's baseline; the spinner draws over it.
                        Image(systemName: status.systemImage)
                            .font(.caption.weight(.semibold))
                            .hidden()
                            .overlay {
                                ProgressView()
                                    .controlSize(.small)
                                    .scaleEffect(13.0 / 20.0)
                                    .tint(status.color(palette))
                            }
                    } else {
                        Image(systemName: status.systemImage)
                            .font(.caption.weight(.semibold))
                    }
                }
                .foregroundStyle(status.color(palette))
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(status.label)
            case .time:
                // An arrangement places the time itself.
                if slots == nil { timeLabel }
            case .none:
                EmptyView()
            }
        }
    }

    /// An arrangement gives the time a place of its own, so a row with nothing else at the end keeps no gap there.
    var showsTrailing: Bool {
        if ThreadRowTrailing.showsQueuedIcon(row) || row.pinned { return true }
        return switch ThreadRowTrailing.resolve(row, snoozeWakeLabel: resolvedSnoozeWakeLabel, canDismissWoke: canDismissWoke) {
        case .time, .none: false
        case .wake, .woke, .status: true
        }
    }

    /// The relative time of a row that shows no status, nothing for another row.
    @ViewBuilder
    var slottedTime: some View {
        if ThreadRowTrailing.resolve(row, snoozeWakeLabel: resolvedSnoozeWakeLabel, canDismissWoke: canDismissWoke) == .time { timeLabel }
    }

    private var timeLabel: some View {
        Group {
            // RN redraws the label when it next changes (`lib/time.ts:32-44`), paused while row is offscreen, tab hidden, or backgrounded (OPT-19).
            if shouldTick {
                TimelineView(ThreadRelativeTimeSchedule(since: thread.updatedAt)) { context in
                    Text(ThreadRelativeTime.label(since: thread.updatedAt, now: context.date, locale: effectiveLocale))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
            } else {
                Text(ThreadRelativeTime.label(since: thread.updatedAt, now: Date(), locale: effectiveLocale))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
        }
    }

    /// RN's Woke label (`thread-list-v2-items.tsx:1106-1135`): bell and bold "Woke" in the warning tone; a tap marks the
    /// wake read, with RN's touch target grown into the row padding.
    @ViewBuilder
    private func wokeLabel(dismissible: Bool) -> some View {
        let label = HStack(spacing: 4) {
            Image(systemName: "bell.badge")
                .font(.caption.weight(.semibold))
            Text(ThreadRowCopy.woke(effectiveLocale))
                .font(.footnote.weight(.bold))
                .lineLimit(1)
        }
        .foregroundStyle(palette.warning.color)
        if dismissible {
            Button { onAction(.dismissWoke) } label: {
                label.padding(10).contentShape(Rectangle()).padding(-10)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(ThreadRowCopy.dismissWoke(effectiveLocale))
        } else {
            label
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(ThreadRowCopy.woke(effectiveLocale))
        }
    }

    @ViewBuilder
    var leadingMark: some View {
        if let provider = ThreadRowLeadingMark.providerID(for: thread) {
            GoatProviderGlyph(provider: provider, size: 14)
                .foregroundStyle(palette.foreground.color)
                .accessibilityHidden(true)
        }
    }

    private var isUnread: Bool { ThreadRowTrailing.isUnread(row) }

    /// RN's row pull request badge (`thread-list-v2-items.tsx:1199-1238`): glyph and monospaced label in the state's
    /// tint; its own tap target inside the row.
    func pullRequestBadge(_ pullRequest: ThreadRowPullRequest) -> some View {
        let badge = pullRequest.badge
        return Button { onOpenPullRequest(pullRequest.route) } label: {
            HStack(spacing: 3) {
                Image(systemName: badge.systemImage)
                    .font(.caption2.weight(.semibold))
                Text(badge.label)
                    .monospaced()
                    .goatFont(.workLog)
                    .lineLimit(1)
            }
            .foregroundStyle(badge.tint(palette))
            // RN grows the touch target into the row padding without moving the badge (`thread-list-v2-items.tsx:1199-1203`).
            .padding(10)
            .contentShape(Rectangle())
            .padding(-10)
        }
        .buttonStyle(.borderless)
        .accessibilityLabel(badge.actionAccessibilityLabel)
    }

    private var resolvedSnoozeWakeLabel: String? {
        if let snoozeWakeLabel, row.depth == 0 {
            return snoozeWakeLabel
        }
        return row.lifecycle.snoozedUntil.map {
            GoatMobileiOSCore.snoozeWakeLabel(until: $0, now: Date(), calendar: .current, locale: effectiveLocale)
        }
    }

    private var accessibilityLabel: String {
        let base = ThreadRowTrailing.accessibilityLabel(
            row,
            timeLabel: ThreadRelativeTime.label(since: thread.updatedAt, now: Date(), locale: effectiveLocale),
            snoozeWakeLabel: resolvedSnoozeWakeLabel,
            machineReachability: effectiveReachability,
            locale: effectiveLocale
        )
        guard row.lifecycle.autoReviewActive else { return base }
        return "\(base), \(GoatL10n.sourceText("Auto review", locale: effectiveLocale))"
    }

    private var accessibilityHint: String {
        ThreadRowCopy.hint(swipeAction: swipe.primary, canSnooze: swipe.snooze != nil, effectiveLocale)
    }
}

/// Renders `ThreadRowMenuEntry` lists as native menu buttons and nested submenus (`More >`, `Arrange >`, `Snooze >`).
struct ThreadRowMenuContent: View {
    let entries: [ThreadRowMenuEntry]
    let onAction: (ThreadRowAction) -> Void

    var body: some View {
        ForEach(entries) { entry in
            if entry.children.isEmpty {
                button(entry)
            } else {
                Menu {
                    ThreadRowMenuContent(entries: entry.children, onAction: onAction)
                } label: {
                    if let image = entry.systemImage { Label(entry.title, systemImage: image) } else { Text(entry.title) }
                }
            }
        }
    }

    @ViewBuilder
    private func button(_ entry: ThreadRowMenuEntry) -> some View {
        Button(role: entry.destructive ? .destructive : nil) {
            if let action = entry.action { onAction(action) }
        } label: {
            if entry.checked {
                Label(entry.title, systemImage: "checkmark")
            } else if let subtitle = entry.subtitle {
                Text(entry.title)
                Text(subtitle)
                if let image = entry.systemImage {
                    Image(systemName: image)
                }
            } else if let image = entry.systemImage {
                Label(entry.title, systemImage: image)
            } else {
                Text(entry.title)
            }
        }
        .disabled(entry.disabled)
    }
}

/// The row's VoiceOver actions beyond opening the thread (RN `rowAccessibilityActions`, `thread-list-v2-items.tsx:588-595`).
enum ThreadRowAccessibility {
    static func actionNames(pullRequest: ThreadPullRequestBadge?) -> [String] {
        pullRequest.map { [$0.actionAccessibilityLabel] } ?? []
    }
}

extension View {
    /// RN's `openPullRequests` row action, named with the badge's action label.
    @ViewBuilder
    func threadRowPullRequestAction(_ pullRequest: ThreadRowPullRequest?, open: @escaping (GoatRoute) -> Void) -> some View {
        if let pullRequest, let name = ThreadRowAccessibility.actionNames(pullRequest: pullRequest.badge).first {
            accessibilityAction(named: Text(name)) { open(pullRequest.route) }
        } else {
            self
        }
    }

    /// RN's `dismissWoke` row action (`thread-list-v2-items.tsx:588-595,1295`).
    @ViewBuilder
    func threadRowDismissWokeAction(_ available: Bool, dismiss: @escaping () -> Void) -> some View {
        if available {
            accessibilityAction(named: Text(ThreadRowCopy.dismissWoke()), dismiss)
        } else {
            self
        }
    }
}
