import SwiftUI

// MARK: - RN-Parity `<remote_reports>` Card View (`RemoteReportCard.tsx`)

struct ThreadRemoteReportsCardView: View {
    @Environment(\.goatPalette) private var palette
    let parsed: ThreadRemoteReportsMessage

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(parsed.reports) { report in
                ThreadSingleRemoteReportCard(report: report)
            }
            if !parsed.outside.isEmpty {
                Text(parsed.outside)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 4)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// What the chevron of a report card does, for VoiceOver.
private func reportToggleLabel(_ isExpanded: Bool, _ locale: Locale) -> String {
    isExpanded ? GoatL10n.sourceText("Hide report", locale: locale) : GoatL10n.sourceText("Show report", locale: locale)
}

private struct ThreadSingleRemoteReportCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.goatOpenThreadReference) private var openThreadReference
    @Environment(\.threadDeliveryContext) private var deliveryContext
    let report: ThreadRemoteReport
    @State private var isExpanded = false

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private func resolveTarget() -> ThreadDeliveryResolvedTarget? {
        guard let threadID = report.threadID, !threadID.isEmpty else { return nil }
        if let resolved = deliveryContext?.resolveThread?(threadID, report.machine) {
            return resolved
        }
        return ThreadDeliveryResolvedTarget(title: nil, openTargetID: threadID, machineName: report.machine)
    }

    private func displayTitle(for target: ThreadDeliveryResolvedTarget?) -> String {
        if let resolvedTitle = target?.title, !resolvedTitle.isEmpty {
            return resolvedTitle
        }
        if let threadID = report.threadID, !threadID.isEmpty {
            return ThreadRemoteReportsParser.shortThreadIDLabel(threadID)
        }
        if let machine = report.machine, !machine.isEmpty {
            return machine
        }
        return MobileFeatureL10n.string(.threadDeliveryReport, locale: effectiveLocale)
    }

    private var statusLabel: String {
        switch report.status {
        case .completed:
            return MobileFeatureL10n.string(.remoteReportCompleted, locale: effectiveLocale)
        case .progress:
            return MobileFeatureL10n.string(.remoteReportInProgress, locale: effectiveLocale)
        case .needsInput:
            return MobileFeatureL10n.string(.remoteReportNeedsInput, locale: effectiveLocale)
        case .failed:
            return MobileFeatureL10n.string(.remoteReportFailed, locale: effectiveLocale)
        case .unknown:
            let trimmed = report.statusText.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? MobileFeatureL10n.string(.remoteReportFallback, locale: effectiveLocale) : trimmed
        }
    }

    private var statusColor: Color {
        switch report.status {
        case .completed: return palette.statusOnline.color
        case .progress: return palette.focus.color
        case .needsInput: return palette.warning.color
        case .failed: return palette.danger.color
        case .unknown: return palette.foregroundMuted.color
        }
    }

    private func openSourceThread(_ target: ThreadDeliveryResolvedTarget?) {
        guard let target, let openThreadReference else { return }
        openThreadReference(target.openTargetID)
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
        let target = resolveTarget()
        let title = displayTitle(for: target)
        let canOpenSourceThread = openThreadReference != nil && target != nil
        let machineLabel = report.machine ?? target?.machineName
        let previewText = report.preview

        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Circle()
                    .fill(statusColor)
                    .frame(width: 8, height: 8)
                    .accessibilityHidden(true)

                if canOpenSourceThread {
                    Button { openSourceThread(target) } label: {
                        HStack(spacing: 4) {
                            Text(title)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            Image(systemName: "arrow.up.right")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                        .frame(minHeight: 32)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(GoatL10n.sourceText("Open \(title)", locale: effectiveLocale))
                } else {
                    Text(title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                }

                if let machine = machineLabel, !machine.isEmpty, machine != title {
                    Text(machine)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(palette.recessedTray.color, in: Capsule())
                }
                Text(statusLabel)
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(statusColor)
                    .lineLimit(1)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(palette.recessedTray.color, in: Capsule())

                Spacer(minLength: 4)

                Button {
                    withAnimation(.snappy(duration: 0.18)) { isExpanded.toggle() }
                } label: {
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 32, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(reportToggleLabel(isExpanded, effectiveLocale))
            }
            .padding(.leading, 14)
            .padding(.trailing, 8)
            .padding(.top, 4)

            if !isExpanded, !previewText.isEmpty {
                Button {
                    withAnimation(.snappy(duration: 0.18)) { isExpanded.toggle() }
                } label: {
                    Text(previewText)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 14)
                        .padding(.bottom, 10)
                        .padding(.top, 2)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            } else if !isExpanded {
                Spacer().frame(height: 6)
            }

            if isExpanded {
                VStack(alignment: .leading, spacing: 8) {
                    if !report.body.isEmpty {
                        ThreadMarkdownRendererView(
                            markdown: report.body,
                            isMutedProse: false,
                            insideBorderedSurface: true
                        )
                        .environment(\.genUiHost, GenUiHostActions(openFile: openFeedFile))
                    }
                    HStack(spacing: 12) {
                        if report.observedByGoat {
                            Text(MobileFeatureL10n.string(.remoteReportObservedByGoat, locale: effectiveLocale))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        if canOpenSourceThread {
                            Button { openSourceThread(target) } label: {
                                HStack(spacing: 4) {
                                    Text(GoatL10n.sourceText("Open thread", locale: effectiveLocale))
                                        .font(.caption.weight(.medium))
                                        .foregroundStyle(palette.foreground.color)
                                    Image(systemName: "arrow.up.right")
                                        .font(.system(size: 10, weight: .medium))
                                        .foregroundStyle(palette.iconMuted.color)
                                        .accessibilityHidden(true)
                                }
                                .frame(minHeight: 32)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                .padding(.horizontal, 14)
                .padding(.bottom, 12)
                .padding(.top, 4)
            }
        }
        .background(palette.card.color, in: shape)
        .overlay(
            shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

// MARK: - RN-Parity Internal / Cross-Thread / Bot Delivery Card View (`InternalSystemMessageRow.tsx`)

/// Outcome of a delegated child, mapped like Web `mapChildNotificationOutcome`: a status that is neither completed nor
/// failed (`interrupted`, `interrupted_by_restart`, `not_started`, `cancelled`) means the child stopped.
enum ThreadChildWakeOutcome: Equatable {
    case completed, failed, needsInput, stopped

    init(status: String?) {
        switch (status ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "completed": self = .completed
        case "failed": self = .failed
        case "needs_input": self = .needsInput
        default: self = .stopped
        }
    }

    func label(locale: Locale) -> String {
        switch self {
        case .completed: MobileFeatureL10n.string(.remoteReportCompleted, locale: locale)
        case .failed: MobileFeatureL10n.string(.remoteReportFailed, locale: locale)
        case .needsInput: MobileFeatureL10n.string(.remoteReportNeedsInput, locale: locale)
        case .stopped: GoatL10n.sourceTextInContext("child-agent", "Stopped", locale: locale)
        }
    }

    func color(in palette: GoatColorPalette) -> Color {
        switch self {
        case .completed: palette.statusOnline.color
        case .failed: palette.danger.color
        case .needsInput: palette.warning.color
        case .stopped: palette.foregroundMuted.color
        }
    }
}

struct ThreadInternalDeliveryCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.goatOpenThreadReference) private var openThreadReference
    @Environment(\.threadDeliveryContext) private var deliveryContext
    @Environment(WorkspaceViewModel.self) private var workspace: WorkspaceViewModel?
    let presentation: ThreadInternalDeliveryPresentation
    let timestampLabel: String
    let attachments: [ThreadMessageAttachment]
    let inlineAttachmentIDs: Set<String>
    let threadRef: GoatThreadRef?
    private let externalExpanded: Binding<Bool>?
    @State private var localExpanded = false

    init(
        presentation: ThreadInternalDeliveryPresentation,
        timestampLabel: String,
        attachments: [ThreadMessageAttachment],
        inlineAttachmentIDs: Set<String>,
        threadRef: GoatThreadRef?,
        expanded: Binding<Bool>? = nil
    ) {
        self.presentation = presentation
        self.timestampLabel = timestampLabel
        self.attachments = attachments
        self.inlineAttachmentIDs = inlineAttachmentIDs
        self.threadRef = threadRef
        self.externalExpanded = expanded
    }

    private var isExpanded: Bool {
        externalExpanded?.wrappedValue ?? localExpanded
    }

    private func toggleExpanded() {
        withAnimation(.snappy(duration: 0.18)) {
            if let externalExpanded {
                externalExpanded.wrappedValue.toggle()
            } else {
                localExpanded.toggle()
            }
        }
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private func resolveSourceTarget() -> ThreadDeliveryResolvedTarget? {
        guard let threadID = presentation.senderThreadID, !threadID.isEmpty else { return nil }
        if let resolved = deliveryContext?.resolveThread?(threadID, presentation.senderMachine) {
            return resolved
        }
        return ThreadDeliveryResolvedTarget(title: nil, openTargetID: threadID, machineName: presentation.senderMachine)
    }

    private func openSourceThread(_ target: ThreadDeliveryResolvedTarget?) {
        guard let target, let openThreadReference else { return }
        openThreadReference(target.openTargetID)
    }

    private var iconName: String {
        switch presentation.kind {
        case .crossThread: return "bubble.left.and.bubble.right"
        case .watchdog: return "exclamationmark.triangle"
        case .runtimeNote: return "arrow.clockwise"
        case .prWatch: return "arrow.triangle.pull"
        case .boardWake: return "square.grid.2x2"
        case .remoteReports, .decision, .systemNotice: return "info.circle"
        case .childWake: return "arrow.turn.down.right"
        }
    }

    static func localizedTitle(
        for presentation: ThreadInternalDeliveryPresentation,
        resolvedTitle: String? = nil,
        locale: Locale
    ) -> String {
        switch presentation.kind {
        case .crossThread:
            if let resolvedTitle, !resolvedTitle.isEmpty {
                return MobileFeatureL10n.formatString(.threadDeliverySentBy, locale: locale, resolvedTitle)
            }
            if let sender = presentation.senderLabel, !sender.isEmpty {
                return MobileFeatureL10n.formatString(.threadDeliverySentBy, locale: locale, sender)
            }
            return MobileFeatureL10n.string(.threadDeliveryCrossThread, locale: locale)
        case .watchdog: return MobileFeatureL10n.string(.threadDeliveryWatchdog, locale: locale)
        case .runtimeNote: return MobileFeatureL10n.string(.threadDeliveryRuntimeNote, locale: locale)
        case .prWatch: return GoatL10n.sourceText("PR update", locale: locale)
        case .boardWake: return GoatL10n.sourceText("Board update", locale: locale)
        case .remoteReports: return MobileFeatureL10n.string(.threadDeliveryReport, locale: locale)
        case .decision: return MobileFeatureL10n.string(.threadDeliveryDecision, locale: locale)
        case .systemNotice: return MobileFeatureL10n.string(.threadDeliverySystem, locale: locale)
        case .childWake:
            // Web `resolveChildWakeTitle`: the held thread's title, the header's title, then the child id.
            for candidate in [resolvedTitle, presentation.senderLabel] {
                if let title = candidate?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty { return title }
            }
            return ThreadRemoteReportsParser.shortThreadIDLabel(presentation.senderThreadID ?? "")
        }
    }

    private var hasVisibleAttachments: Bool {
        !SentMediaPresentation.visible(attachments, inline: inlineAttachmentIDs).isEmpty
    }

    private var hasReport: Bool {
        hasVisibleAttachments || !presentation.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// One row: the title opens the child thread, everything after it expands the report. The time moves to the
    /// expanded footer so the title keeps the width, and stays in the row when there is nothing to expand.
    private func childWakeHeader(title: String, target: ThreadDeliveryResolvedTarget?) -> some View {
        let outcome = ThreadChildWakeOutcome(status: presentation.childStatus)
        let status = outcome.label(locale: effectiveLocale)
        // At accessibility sizes the status needs its own line, or it would squeeze the title down to an ellipsis.
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
            : AnyLayout(HStackLayout(spacing: 8))
        return layout {
            HStack(spacing: 8) {
                Circle()
                    .fill(outcome.color(in: palette))
                    .frame(width: 8, height: 8)
                    .accessibilityHidden(true)
                if openThreadReference != nil, target != nil {
                    Button { openSourceThread(target) } label: {
                        HStack(spacing: 4) {
                            childWakeTitle(title)
                            Image(systemName: "arrow.up.right")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(GoatL10n.sourceText("Open \(title)", locale: effectiveLocale))
                } else {
                    childWakeTitle(title)
                }
            }
            .layoutPriority(1)
            if hasReport {
                Button { toggleExpanded() } label: { childWakeTrailing(status: status, outcome: outcome) }
                    .buttonStyle(.plain)
                    .accessibilityLabel("\(status), \(reportToggleLabel(isExpanded, effectiveLocale))")
            } else {
                childWakeTrailing(status: status, outcome: outcome)
            }
        }
        .padding(.leading, 14)
        .padding(.trailing, hasReport ? 8 : 14)
        .padding(.vertical, 2)
    }

    private func childWakeTitle(_ title: String) -> some View {
        Text(title)
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(palette.foreground.color)
            .lineLimit(isExpanded ? nil : (dynamicTypeSize.isAccessibilitySize ? 3 : 1))
            .multilineTextAlignment(.leading)
            .padding(.vertical, 8)
    }

    @ViewBuilder
    private var childWakeTimestamp: some View {
        if !timestampLabel.isEmpty {
            Text(timestampLabel)
                .font(ThreadRNFeedStyle.footerTimestampFont)
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize()
        }
    }

    private func childWakeTrailing(status: String, outcome: ThreadChildWakeOutcome) -> some View {
        HStack(spacing: 8) {
            Text(status)
                .font(.caption2.weight(.medium))
                .foregroundStyle(outcome.color(in: palette))
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(palette.recessedTray.color, in: Capsule())
                .fixedSize()
            Spacer(minLength: 0)
            if !hasReport {
                childWakeTimestamp
            } else {
                Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 24)
            }
        }
        .padding(.vertical, dynamicTypeSize.isAccessibilitySize ? 8 : 0)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }

    var body: some View {
        if let bot = presentation.senderBot {
            CrossThreadBotRowView(
                bot: bot, machineName: presentation.senderMachine, preview: collapsedLine, note: timestampLabel, isExpanded: isExpanded,
                onToggle: toggleExpanded,
                onOpen: workspace.map { workspace in { workspace.openBotChat(bot, threadID: presentation.senderThreadID) } },
                loadAvatar: workspace?.botAvatarLoader
            ) { report }
        } else {
            card
        }
    }

    /// One line of another thread's message. Every other delivery keeps its own summary.
    private var collapsedLine: String {
        guard presentation.kind == .crossThread else { return presentation.summary }
        return CrossThreadText.trimmed(CrossThreadText.preview(presentation.body)) ?? presentation.summary
    }

    @ViewBuilder
    private var report: some View {
        VStack(alignment: .leading, spacing: 8) {
            if hasVisibleAttachments {
                ThreadMessageAttachmentsView(
                    attachments: attachments,
                    threadRef: threadRef,
                    inlineAttachmentIDs: inlineAttachmentIDs
                )
            }
            if !presentation.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                ThreadMarkdownRendererView(
                    markdown: presentation.body,
                    isMutedProse: false,
                    insideBorderedSurface: true
                )
                .environment(\.genUiHost, GenUiHostActions(openFile: openFeedFile))
            }
        }
    }

    private var card: some View {
        let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
        let sourceTarget = resolveSourceTarget()
        let canOpenSourceThread = openThreadReference != nil && sourceTarget != nil
        let title = Self.localizedTitle(
            for: presentation,
            resolvedTitle: sourceTarget?.title,
            locale: effectiveLocale
        )
        let badge = presentation.watchdogCode?.replacingOccurrences(of: "_", with: " ")
        let isChildWake = presentation.kind == .childWake

        return VStack(alignment: .leading, spacing: 0) {
            if isChildWake {
                childWakeHeader(title: title, target: sourceTarget)
            } else {
                HStack(spacing: 8) {
                    Image(systemName: iconName)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)

                    if canOpenSourceThread {
                        Button { openSourceThread(sourceTarget) } label: {
                            HStack(spacing: 4) {
                                Text(title)
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                Image(systemName: "arrow.up.right")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(palette.iconMuted.color)
                                    .accessibilityHidden(true)
                            }
                            .frame(minHeight: 32)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(GoatL10n.sourceText("Open \(title)", locale: effectiveLocale))
                    } else {
                        Text(title)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }

                    if let badge, !badge.isEmpty {
                        Text(badge)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 2)
                            .background(palette.recessedTray.color, in: Capsule())
                    }
                    Spacer(minLength: 4)
                    if !timestampLabel.isEmpty {
                        Text(timestampLabel)
                            .font(ThreadRNFeedStyle.footerTimestampFont)
                            .monospacedDigit()
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Button {
                        toggleExpanded()
                    } label: {
                        Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(width: 32, height: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
                .padding(.leading, 14)
                .padding(.trailing, 8)
                .padding(.top, 4)
            }

            if isChildWake, !isExpanded {
                EmptyView()
            } else if !isExpanded, !collapsedLine.isEmpty {
                Button {
                    toggleExpanded()
                } label: {
                    Text(collapsedLine)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(presentation.kind == .crossThread && !dynamicTypeSize.isAccessibilitySize ? 1 : 2)
                        .multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 14)
                        .padding(.bottom, 10)
                        .padding(.top, 2)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            } else if !isExpanded {
                Spacer().frame(height: 6)
            }

            if isExpanded {
                VStack(alignment: .leading, spacing: 8) {
                    report
                    if canOpenSourceThread || isChildWake {
                        HStack(spacing: 8) {
                            if canOpenSourceThread {
                                Button { openSourceThread(sourceTarget) } label: {
                                    HStack(spacing: 4) {
                                        Text(GoatL10n.sourceText("Open thread", locale: effectiveLocale))
                                            .font(.caption.weight(.medium))
                                            .foregroundStyle(palette.foreground.color)
                                        Image(systemName: "arrow.up.right")
                                            .font(.system(size: 10, weight: .medium))
                                            .foregroundStyle(palette.iconMuted.color)
                                            .accessibilityHidden(true)
                                    }
                                    .frame(minHeight: 32)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                            }
                            if isChildWake {
                                Spacer(minLength: 0)
                                childWakeTimestamp
                            }
                        }
                    }
                }
                .padding(.horizontal, 14)
                .padding(.bottom, 12)
                .padding(.top, 4)
            }
        }
        .background(palette.card.color, in: shape)
        .overlay(
            shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
