import SwiftUI

/// Inline Worktree Setup status card (`B18-THR-01`, RN `worktree-setup-card.tsx`, GOAT 2 Recessed Precision).
/// Shows active preparation stages, elapsed duration, quick Cancel action while running, and a Details button
/// that opens `ThreadWorktreeSetupSheetView`. After agent handoff, collapses to a quiet chip or stays silent
/// when healthy (`PHIL-02`).
public struct ThreadWorktreeSetupCardView: View {
    @Environment(\.goatPalette) private var palette
    public let snapshot: WorktreeSetupSnapshot
    public let turnStarted: Bool
    public let detailsOpen: Bool
    public let isCancelling: Bool
    public let cancelErrorMessage: String?
    public let onOpenDetails: () -> Void
    public let onCancel: () -> Void
    /// Goes on in a new thread in the project folder; nil when there is nothing to start it with.
    var onWorkLocally: (() -> Void)? = nil
    var workspaceActions: ThreadWorkspaceActionState?
    @Environment(\.locale) private var locale
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    public init(
        snapshot: WorktreeSetupSnapshot,
        turnStarted: Bool,
        detailsOpen: Bool,
        isCancelling: Bool = false,
        cancelErrorMessage: String? = nil,
        onOpenDetails: @escaping () -> Void,
        onCancel: @escaping () -> Void
    ) {
        self.snapshot = snapshot
        self.turnStarted = turnStarted
        self.detailsOpen = detailsOpen
        self.isCancelling = isCancelling
        self.cancelErrorMessage = cancelErrorMessage
        self.onOpenDetails = onOpenDetails
        self.onCancel = onCancel
    }

    /// The card with its second way on (Android ThreadQueueStrip.kt:328).
    func workingLocally(_ state: ThreadWorkspaceActionState, _ action: (() -> Void)?) -> Self {
        var card = self
        card.workspaceActions = state
        card.onWorkLocally = action
        return card
    }

    func workingLocally(
        _ viewModel: ThreadDetailViewModel, cancelling setup: ThreadWorktreeSetupController, openThread: ((String, String) -> Void)?
    ) -> Self {
        workingLocally(viewModel.workspaceActions, viewModel.canWorkLocally ? {
            Task { await viewModel.workLocally(cancelling: setup) { openThread?($0.threadId, $0.environmentId) } }
        } : nil)
    }

    private var isRunning: Bool { snapshot.phase == .running }
    private var isSwitching: Bool { workspaceActions?.running == .workLocally }
    private var offersWorkLocally: Bool { onWorkLocally != nil && snapshot.phase != .done }
    private var hasFailure: Bool {
        snapshot.phase == .failed || snapshot.stages.contains { $0.status == .failed }
    }

    private var headerTitle: String {
        switch snapshot.phase {
        case .running: return GoatL10n.sourceText("Setting up worktree…", locale: effectiveLocale)
        case .cancelled: return GoatL10n.sourceText("Worktree setup cancelled", locale: effectiveLocale)
        case .failed: return GoatL10n.sourceText("Worktree setup failed", locale: effectiveLocale)
        case .done: return hasFailure ? GoatL10n.sourceText("Setup script failed", locale: effectiveLocale) : GoatL10n.sourceText("Worktree ready", locale: effectiveLocale)
        }
    }

    private var settledIconName: String {
        if hasFailure { return "exclamationmark.circle" }
        return snapshot.phase == .cancelled ? "xmark.circle" : "checkmark.circle"
    }

    public var body: some View {
        Group { card }.onChange(of: isRunning) { _, runs in workspaceActions?.setupChanged(isRunning: runs) }
    }

    @ViewBuilder
    private var card: some View {
        if workspaceActions?.leftWorktree == true, !isRunning {
            // The work goes on in another thread, so how this setup ended no longer matters.
            EmptyView()
        } else if WorktreeSetupLogic.handedOff(snapshot, turnStarted: turnStarted) {
            if isRunning {
                compactSummaryRow(title: GoatL10n.sourceText("Setting up worktree…", locale: effectiveLocale), failed: false)
            } else if WorktreeSetupLogic.wentWrong(snapshot) {
                compactSummaryRow(title: headerTitle, failed: hasFailure)
            }
        } else {
            if isRunning && !detailsOpen {
                TimelineView(.periodic(from: .now, by: 1)) { context in
                    fullCard(now: context.date)
                }
            } else {
                fullCard(now: Date())
            }
        }
    }

    private func fullCard(now: Date) -> some View {
        let visibleStages = snapshot.stages.filter { $0.id != .agent }
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                if isRunning && !detailsOpen {
                    ProgressView()
                        .controlSize(.mini)
                        .tint(palette.foregroundMuted.color)
                } else {
                    Image(systemName: settledIconName)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(hasFailure ? palette.danger.color : palette.foregroundMuted.color)
                }

                Text(headerTitle)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(hasFailure ? palette.danger.color : palette.foreground.color)
                    .lineLimit(1)

                Spacer(minLength: 4)

                if let elapsed = WorktreeSetupLogic.formatElapsed(start: snapshot.startedAt, end: snapshot.endedAt, now: now) {
                    Text(elapsed)
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(palette.foregroundMuted.color)
                }

                if isRunning {
                    Button(role: .destructive, action: onCancel) {
                        if isCancelling {
                            ProgressView()
                                .controlSize(.mini)
                        } else {
                            Text(GoatL10n.sourceText("Cancel", locale: effectiveLocale))
                                .font(.caption.weight(.medium))
                        }
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(palette.danger.color)
                    .disabled(isCancelling || isSwitching)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .padding(.horizontal, 4)
                    .accessibilityLabel(GoatL10n.sourceText("Cancel worktree setup", locale: effectiveLocale))
                }

                Button(action: onOpenDetails) {
                    HStack(spacing: 4) {
                        Text(GoatL10n.sourceText("Details", locale: effectiveLocale))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .padding(.leading, 4)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Worktree setup details", locale: effectiveLocale))
            }
            .padding(.horizontal, 12)
            .overlay(alignment: .bottom) {
                if !visibleStages.isEmpty {
                    Rectangle()
                        .fill(palette.border.color)
                        .frame(height: GoatTokens.Layout.borderWidth)
                }
            }

            if !visibleStages.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(visibleStages) { stage in
                        WorktreeSetupStageRowView(
                            stage: stage,
                            scriptName: snapshot.setupScript?.name,
                            now: now,
                            compact: true,
                            animate: !detailsOpen
                        )
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
            }

            if offersWorkLocally { workLocallyButton }

            if let failure = workspaceActions?.failure, failure.action == .workLocally {
                Text(failure.message)
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 12)
                    .padding(.bottom, 8)
            }

            if let cancelErrorMessage, !cancelErrorMessage.isEmpty {
                Text(cancelErrorMessage)
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 12)
                    .padding(.bottom, 8)
            }
        }
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 6)
        .threadFeedTapExcluded()
        .accessibilityElement(children: .contain)
        .accessibilityLabel(GoatL10n.sourceText("Worktree setup", locale: effectiveLocale))
    }

    private var workLocallyButton: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return Button { onWorkLocally?() } label: {
            HStack(spacing: 6) {
                if isSwitching { ProgressView().controlSize(.mini) }
                Text(ThreadConversationL10n.workLocally(effectiveLocale)).font(.caption.weight(.medium))
            }
            .foregroundStyle(palette.foreground.color)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isSwitching || isCancelling)
        .padding(.horizontal, 12)
        .accessibilityHint(ThreadConversationL10n.workLocallyHint(effectiveLocale))
    }

    private func compactSummaryRow(title: String, failed: Bool) -> some View {
        Button(action: onOpenDetails) {
            HStack(spacing: 8) {
                if isRunning && !detailsOpen {
                    ProgressView()
                        .controlSize(.mini)
                        .tint(palette.foregroundMuted.color)
                } else {
                    Image(systemName: settledIconName)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(failed ? palette.danger.color : palette.foregroundMuted.color)
                }
                Text(title)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(failed ? palette.danger.color : palette.foregroundMuted.color)
                    .lineLimit(1)
                Spacer(minLength: 8)
                Text(GoatL10n.sourceText("Details", locale: effectiveLocale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                Image(systemName: "chevron.right")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
        }
        .buttonStyle(.plain)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 6)
        .threadFeedTapExcluded()
        .accessibilityLabel(GoatL10n.sourceText("Worktree setup details", locale: effectiveLocale))
    }
}

/// Full Worktree Setup detail sheet (`worktree-setup-sheet.tsx` + `worktree-setup-card.tsx` `WorktreeSetupDetails`).
/// Stage rows sit directly on the recessed sheet canvas so `WorktreeSetupOutputTailView` is the sole bordered well (`PHIL-01`).
public struct ThreadWorktreeSetupSheetView: View {
    @Environment(\.locale) private var locale
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Environment(\.goatPalette) private var palette
    public let snapshot: WorktreeSetupSnapshot
    public let isCancelling: Bool
    public let cancelErrorMessage: String?
    public let onCancel: () -> Void
    public let onClose: () -> Void

    public init(
        snapshot: WorktreeSetupSnapshot,
        isCancelling: Bool = false,
        cancelErrorMessage: String? = nil,
        onCancel: @escaping () -> Void,
        onClose: @escaping () -> Void
    ) {
        self.snapshot = snapshot
        self.isCancelling = isCancelling
        self.cancelErrorMessage = cancelErrorMessage
        self.onCancel = onCancel
        self.onClose = onClose
    }

    public var body: some View {
        NavigationStack {
            Group {
                if snapshot.phase == .running {
                    TimelineView(.periodic(from: .now, by: 1)) { context in
                        sheetContent(now: context.date)
                    }
                } else {
                    sheetContent(now: Date())
                }
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(GoatL10n.sourceText("Worktree setup", locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(GoatL10n.sourceText("Done", locale: effectiveLocale), action: onClose)
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    private func sheetContent(now: Date) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if snapshot.branch != nil || snapshot.baseRef != nil || snapshot.worktreePath != nil {
                    VStack(alignment: .leading, spacing: 6) {
                        if let branch = snapshot.branch {
                            metadataRow(label: GoatL10n.sourceText("Branch", locale: effectiveLocale), value: branch)
                        }
                        if let baseRef = snapshot.baseRef {
                            metadataRow(label: GoatL10n.sourceText("Base", locale: effectiveLocale), value: baseRef)
                        }
                        if let path = snapshot.worktreePath {
                            metadataRow(label: GoatL10n.sourceText("Worktree", locale: effectiveLocale), value: path)
                        }
                    }
                    .padding(12)
                    .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                }

                // Flat stage rows directly on the sheet canvas so `WorktreeSetupOutputTailView` is never box-in-box (`PHIL-01`).
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(snapshot.stages) { stage in
                        WorktreeSetupStageRowView(
                            stage: stage,
                            scriptName: snapshot.setupScript?.name,
                            now: now,
                            compact: false,
                            animate: true
                        )
                        if !stage.tail.isEmpty {
                            WorktreeSetupOutputTailView(
                                lines: stage.tail,
                                failed: stage.status == .failed
                            )
                        }
                    }
                }
                .padding(.horizontal, 4)

                if let errorText = snapshot.error, !errorText.isEmpty {
                    Text(errorText)
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                        .textSelection(.enabled)
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(palette.diffRemoveSurface.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }

                if let cancelErrorMessage, !cancelErrorMessage.isEmpty {
                    Text(cancelErrorMessage)
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                        .padding(.horizontal, 4)
                }

                if snapshot.phase == .running {
                    HStack {
                        Spacer(minLength: 0)
                        Button(role: .destructive, action: onCancel) {
                            HStack(spacing: 6) {
                                if isCancelling {
                                    ProgressView()
                                        .controlSize(.small)
                                }
                                Text(isCancelling ? GoatL10n.sourceText("Cancelling…", locale: effectiveLocale) : GoatL10n.sourceText("Cancel setup", locale: effectiveLocale))
                                    .font(.subheadline.weight(.medium))
                            }
                            .padding(.horizontal, 14)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        }
                        .buttonStyle(.bordered)
                        .tint(palette.danger.color)
                        .disabled(isCancelling)
                        .accessibilityLabel(GoatL10n.sourceText("Cancel worktree setup", locale: effectiveLocale))
                    }
                    .padding(.top, 4)
                }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
    }

    private func metadataRow(label: String, value: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(width: 64, alignment: .leading)
            Text(value)
                .font(.caption.monospaced())
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)
                .textSelection(.enabled)
        }
    }
}

private struct WorktreeSetupStageRowView: View {
    @Environment(\.locale) private var locale
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Environment(\.goatPalette) private var palette
    let stage: WorktreeSetupStage
    let scriptName: String?
    let now: Date
    let compact: Bool
    let animate: Bool

    private var label: String {
        if stage.id == .setupScript, let scriptName, !scriptName.isEmpty {
            return scriptName
        }
        return stage.id.localizedLabel(locale: effectiveLocale)
    }

    private var detailText: String? {
        switch stage.status {
        case .pending:
            return nil
        case .skipped:
            return stage.detail ?? GoatL10n.sourceText("skipped", locale: effectiveLocale)
        case .running where stage.id == .checkout && stage.percent != nil:
            return "\(stage.percent ?? 0)%"
        default:
            return stage.detail
        }
    }

    private var localizedStatus: String {
        switch stage.status {
        case .pending: GoatL10n.sourceText("pending", locale: effectiveLocale)
        case .running: GoatL10n.sourceText("running", locale: effectiveLocale)
        case .done: GoatL10n.sourceText("done", locale: effectiveLocale)
        case .skipped: GoatL10n.sourceText("skipped", locale: effectiveLocale)
        case .warning: GoatL10n.sourceText("warning", locale: effectiveLocale)
        case .failed: GoatL10n.sourceText("failed", locale: effectiveLocale)
        }
    }

    private var iconName: String {
        switch stage.status {
        case .pending: return "circle"
        case .running: return "clock"
        case .done: return "checkmark"
        case .skipped: return "minus"
        case .warning: return "exclamationmark.triangle"
        case .failed: return "xmark"
        }
    }

    private var iconColor: Color {
        switch stage.status {
        case .failed: return palette.danger.color
        case .warning: return palette.warning.color
        default: return palette.foregroundMuted.color
        }
    }

    var body: some View {
        HStack(spacing: 8) {
            ZStack {
                if stage.status == .running && animate {
                    ProgressView()
                        .controlSize(.mini)
                        .tint(palette.foregroundMuted.color)
                } else {
                    Image(systemName: iconName)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(iconColor)
                }
            }
            .frame(width: 22)

            Text(label)
                .font(.subheadline)
                .foregroundStyle(stage.status == .failed ? palette.danger.color : palette.foregroundMuted.color)
                .lineLimit(1)

            Spacer(minLength: 6)

            if let detailText, !detailText.isEmpty {
                Text(detailText)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }

            if stage.status != .pending && stage.status != .skipped,
               let elapsed = WorktreeSetupLogic.formatElapsed(start: stage.startedAt, end: stage.endedAt, now: now) {
                Text(elapsed)
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .frame(minHeight: compact ? 30 : GoatTokens.Layout.minTouchTarget)
        .opacity(stage.status == .pending ? 0.4 : 1.0)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(label), \(localizedStatus)")
    }
}

private struct WorktreeSetupOutputTailView: View {
    @Environment(\.locale) private var locale
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Environment(\.goatPalette) private var palette
    let lines: [String]
    let failed: Bool

    var body: some View {
        let slots: [String] = (0..<4).map { idx in
            let lineIndex = lines.count - 4 + idx
            if lineIndex >= 0, lineIndex < lines.count, !lines[lineIndex].isEmpty {
                return lines[lineIndex]
            }
            return "\u{00A0}"
        }
        VStack(alignment: .leading, spacing: 2) {
            ForEach(Array(slots.enumerated()), id: \.offset) { _, line in
                Text(line)
                    .font(.caption2.monospaced())
                    .foregroundStyle(failed ? palette.danger.color : palette.foregroundMuted.color)
                    .lineLimit(1)
                    .textSelection(.enabled)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(
            failed ? palette.diffRemoveSurface.color : palette.groupedCard.color,
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.leading, 30)
        .padding(.bottom, 6)
        .accessibilityLabel(GoatL10n.sourceText("Setup script output", locale: effectiveLocale))
    }
}
