import SwiftUI

/// Bot Identity / Settings Overview hero card at the top of the Bot Home sheet
/// (RN `MobileBotWork.tsx` identity + status + customize/settings + memory entry parity).
struct GoatBotHomeIdentityHeroCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var isConnected: Bool { viewModel.bot?.isConnected == true }

    var body: some View {
        let botName = viewModel.bot?.name ?? "GOAT Bot"
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                BotFaceAvatarView(
                    face: viewModel.bot?.face,
                    botID: viewModel.bot?.id ?? "goat",
                    isMain: viewModel.bot?.isMain ?? true,
                    machineID: viewModel.bot?.machineID,
                    size: 52,
                    eyeColor: palette.groupedCard.color,
                    loadAvatar: viewModel.loadAvatar
                )
                .moving(viewModel.faceMotion)
                VStack(alignment: .leading, spacing: 4) {
                    Text(botName)
                        .font(.headline)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    HStack(spacing: 6) {
                        Circle()
                            .fill(isConnected ? palette.foreground.color : palette.iconMuted.color)
                            .frame(width: 7, height: 7)
                            .accessibilityHidden(true)
                        let hostText = viewModel.machineLabel.trimmingCharacters(in: .whitespacesAndNewlines)
                        let statusText = isConnected
                            ? GoatBotHomeL10n.onlineBadge(locale: effectiveLocale)
                            : GoatBotHomeL10n.offlineBadge(locale: effectiveLocale)
                        Text(hostText.isEmpty ? statusText : "\(hostText) · \(statusText)")
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                        if viewModel.bot?.isHubHosted == true {
                            Text(BotL10n.hub(effectiveLocale))
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(palette.recessedTray.color, in: Capsule())
                        }
                    }
                    if let modelLabel = viewModel.activeModelLabel, !modelLabel.isEmpty {
                        Text(modelLabel)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 2)
                            .background(palette.recessedTray.color, in: Capsule())
                    }
                }
                Spacer(minLength: 0)
            }

            GoatBotHomeStatusLinesView(viewModel: viewModel)

            if viewModel.canEditMember || viewModel.showsBotSettingsAction || viewModel.showsMemoryAction {
                GoatBotWrapLayout(spacing: 8) {
                    if viewModel.canEditMember {
                        homeHeroChip(icon: "pencil", title: GoatBotParityCopy(effectiveLocale).editBot) {
                            Task { await viewModel.openMemberEditor() }
                        }
                    }
                    if viewModel.showsBotSettingsAction {
                        homeHeroChip(
                            icon: "slider.horizontal.3",
                            title: GoatBotHomeL10n.botSettingsAction(locale: effectiveLocale),
                            action: viewModel.openBotSettings
                        )
                    }
                    if viewModel.showsMemoryAction {
                        homeHeroChip(
                            icon: "brain",
                            title: GoatBotHomeL10n.memoryAction(locale: effectiveLocale),
                            action: viewModel.openMemory
                        )
                    }
                }
            }
            if let bot = viewModel.bot, let pin = viewModel.navigation.pinSwitch(bot) {
                BotPinSwitchRow(pin: pin) { pinned in
                    GoatHaptics.shared.tactileStep()
                    viewModel.navigation.setPinned(bot, pinned)
                }
            }
            if let error = viewModel.parity.memberError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
            }
        }
        .sheet(item: Binding(get: { viewModel.parity.memberEditor }, set: { if $0 == nil { viewModel.closeMemberEditor() } })) { editor in
            GoatBotMemberEditorSheet(viewModel: viewModel, editor: viewModel.parity.memberEditor ?? editor)
                .environment(\.goatPalette, palette)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatBotHomeCard(palette)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 4)
    }

    private func homeHeroChip(icon: String, title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Image(systemName: icon)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 36)
            .background(palette.screen.color, in: Capsule())
            .overlay(
                Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
            )
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        }
        .buttonStyle(.plain)
    }
}

/// Recent & active work threads section inside Bot Home (RN `MobileBotWork.tsx` + `MobileBotTaskList.tsx`
/// + `mobileBotWorkDetails.tsx` parity): collapses finished rows past `MOBILE_COLLAPSED_FINISHED = 2` and long
/// running or waiting lists behind `"Show more (N)"`,
/// supports per-task `"Show work"` / `"Hide work"` expandable details (with long-summary fold & collapsible
/// `"Activity"`), and a collapsible `"Snoozed"` section.
struct GoatBotHomeWorkSectionView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var revealLimit = GoatBotHomeWorkPartition.revealStep
    @State private var board: GoatBotBoardHandoffModel?
    let viewModel: GoatBotFullViewModel

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let partition = viewModel.homeWorkPartition
        let expanded = viewModel.showAllFinishedWork
        let visible = partition.visibleRows(expanded: expanded, revealLimit: revealLimit)
        let primaryItems = visible.items
        let canCollapse = expanded && partition.visibleRows(expanded: false).hiddenCount > 0
        let hasFoldControl = visible.hiddenCount > 0 || canCollapse

        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .bottom, spacing: 8) {
                Text(GoatBotHomeL10n.workTitle(locale: effectiveLocale))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityAddTraits(.isHeader)
                if !viewModel.activeWork.isEmpty {
                    Text("\(viewModel.activeWork.count)")
                        .font(.caption2.weight(.semibold))
                        .monospacedDigit()
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(palette.recessedTray.color, in: Capsule())
                }
            }
            .frame(minHeight: GoatBotFullMetrics.homeSectionHeaderHeight, alignment: .bottom)
            .padding(.bottom, 8)
            .padding(.horizontal, 4)

            VStack(alignment: .leading, spacing: 0) {
                if partition.isEmpty {
                    Text(GoatBotHomeL10n.workEmpty(botName: viewModel.bot?.name ?? "GOAT Bot", locale: effectiveLocale))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                } else {
                    ForEach(Array(primaryItems.enumerated()), id: \.element.id) { index, item in
                        if index > 0 { hairline }
                        workItemRow(item)
                    }
                    if hasFoldControl {
                        if !primaryItems.isEmpty { hairline }
                        HStack(spacing: 0) {
                            if visible.hiddenCount > 0 {
                                foldButton(GoatBotHomeL10n.showMore(count: visible.hiddenCount, locale: effectiveLocale)) {
                                    if expanded {
                                        revealLimit += GoatBotHomeWorkPartition.revealStep
                                    } else {
                                        viewModel.toggleFinishedWork()
                                    }
                                }
                            }
                            if canCollapse {
                                foldButton(GoatBotHomeL10n.showLess(locale: effectiveLocale)) {
                                    viewModel.toggleFinishedWork()
                                }
                            }
                        }
                    }
                    if !partition.snoozed.isEmpty {
                        if !primaryItems.isEmpty || hasFoldControl { hairline }
                        snoozedSection(partition.snoozed)
                    }
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatBotHomeCard(palette)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .onChange(of: expanded) { _, isExpanded in
            if !isExpanded { revealLimit = GoatBotHomeWorkPartition.revealStep }
        }
        .onChange(of: viewModel.bot?.id) { _, _ in board = nil }
        .sheet(item: $board) { board in
            GoatBotBoardHandoffSheet(model: board) { viewModel.navigation.openThread(board.workThreadID) }
                .environment(\.goatPalette, palette)
        }
    }

    private func foldButton(_ title: String, action: @escaping () -> Void) -> some View {
        Button {
            withAnimation(.snappy(duration: 0.18), action)
        } label: {
            Text(title)
                .font(.subheadline.weight(.medium))
                .monospacedDigit()
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .center)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private var hairline: some View {
        Rectangle()
            .fill(palette.hairlineColor)
            .frame(height: GoatTokens.Layout.hairlineWidth)
            .accessibilityHidden(true)
    }

    @ViewBuilder
    private func workItemRow(_ item: GoatBotHomeWorkItem) -> some View {
        let expanded = viewModel.isWorkDetailsExpanded(item.id)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                workThreadButton(item.thread)
                if viewModel.offersBoard {
                    Button { board = viewModel.boardHandoff(for: item.thread, scopedID: scopedID(item.thread)) } label: {
                        Text(BotL10n.board(effectiveLocale))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 10)
                            .frame(minHeight: 32)
                            .background(palette.recessedTray.color, in: Capsule())
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("\(BotL10n.board(effectiveLocale)), \(item.thread.title)")
                }
                if item.hasExpandableDetails {
                    Button {
                        withAnimation(.snappy(duration: 0.18)) {
                            viewModel.toggleWorkDetails(item.id)
                        }
                    } label: {
                        Text(expanded
                            ? GoatBotHomeL10n.hideWork(locale: effectiveLocale)
                            : GoatBotHomeL10n.showWork(locale: effectiveLocale))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 10)
                            .frame(minHeight: 32)
                            .background(palette.recessedTray.color, in: Capsule())
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityValue(expanded ? BotL10n.expanded(effectiveLocale) : BotL10n.collapsed(effectiveLocale))
                }
            }
            if expanded {
                GoatBotHomeWorkDetailsView(
                    item: item,
                    isActivityExpanded: viewModel.isWorkActivityExpanded(item.id),
                    onToggleActivity: { viewModel.toggleWorkActivity(item.id) },
                    onOpenThread: { openThread($0) }
                )
            }
        }
    }

    @ViewBuilder
    private func snoozedSection(_ snoozed: [GoatBotHomeWorkItem]) -> some View {
        Button {
            withAnimation(.snappy(duration: 0.18)) {
                viewModel.toggleSnoozedWork()
            }
        } label: {
            HStack(spacing: 6) {
                Text(GoatBotHomeL10n.snoozedTitle(count: snoozed.count, locale: effectiveLocale))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 0)
                Image(systemName: viewModel.showSnoozedWork ? "chevron.down" : "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityValue(viewModel.showSnoozedWork ? BotL10n.expanded(effectiveLocale) : BotL10n.collapsed(effectiveLocale))

        if viewModel.showSnoozedWork {
            ForEach(snoozed) { item in
                workThreadButton(item.thread)
                    .padding(.leading, 10)
            }
        }
    }

    private func workThreadButton(_ thread: ThreadSummary) -> some View {
        let isRunning = thread.status == .working || thread.runState == .running
        let dotColor: Color = isRunning
            ? palette.foreground.color
            : (GoatBotHomeWorkItem(thread: thread).isWaiting ? palette.warning.color : palette.iconMuted.color)
        let title = BotL10n.threadTitle(thread.title, effectiveLocale)
        let presentation = GoatBotHomeWorkRowPresentation(thread, clock: viewModel.clock, locale: effectiveLocale)
        return Button {
            openThread(thread)
        } label: {
            HStack(spacing: 10) {
                Circle()
                    .fill(dotColor)
                    .frame(width: 8, height: 8)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    HStack(spacing: 6) {
                        if presentation.isFailed {
                            Image(systemName: "exclamationmark.octagon")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(palette.danger.color)
                                .accessibilityLabel(presentation.statusLabel)
                        }
                        Text(presentation.detail)
                            .font(.caption)
                            .foregroundStyle(presentation.isFailed ? palette.danger.color : palette.foregroundMuted.color)
                            .lineLimit(1)
                        if let kindLabel = presentation.kindLabel {
                            Text(kindLabel)
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(palette.recessedTray.color, in: Capsule())
                        }
                    }
                }
                Spacer(minLength: 8)
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(title). \(presentation.accessibilityLabel)")
    }

    private func openThread(_ thread: ThreadSummary) {
        viewModel.navigation.openThread(scopedID(thread))
    }

    private func scopedID(_ thread: ThreadSummary) -> String {
        if HostScopedThreadID.parse(thread.id) == nil, !thread.machineID.isEmpty {
            HostScopedThreadID.format(environmentID: thread.machineID, threadID: thread.id)
        } else {
            thread.id
        }
    }
}

/// Computers summary section inside Bot Home (RN `mobileBotComputerItems` parity).
struct GoatBotHomeComputersSectionView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let total = viewModel.homeMachines.count
        let online = viewModel.homeMachines.filter { $0.status.countsAsOnline }.count
        let summary = GoatBotHomeL10n.computersOnlineSummary(online: online, total: total, locale: effectiveLocale)
        let hostTitle = viewModel.machineLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? GoatBotHomeL10n.computersTitle(locale: effectiveLocale)
            : viewModel.machineLabel

        VStack(alignment: .leading, spacing: 0) {
            Text(GoatBotHomeL10n.computersTitle(locale: effectiveLocale))
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, minHeight: GoatBotFullMetrics.homeSectionHeaderHeight, alignment: .bottomLeading)
                .padding(.bottom, 8)
                .padding(.horizontal, 4)
                .accessibilityAddTraits(.isHeader)

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 12) {
                    Image(systemName: "desktopcomputer")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 28, height: 28)
                        .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(hostTitle)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Text(summary)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                    }
                    Spacer(minLength: 0)
                }
                if viewModel.showsMachinesAction || viewModel.showsPairMachineAction {
                    HStack(spacing: 8) {
                        if viewModel.showsMachinesAction {
                            GoatBotActionChip(label: GoatBotHomeL10n.manageAction(locale: effectiveLocale)) {
                                viewModel.openMachines()
                            }
                        }
                        if viewModel.showsPairMachineAction {
                            GoatBotActionChip(label: GoatBotHomeL10n.pairComputerAction(locale: effectiveLocale)) {
                                viewModel.openPairMachine()
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, GoatTokens.Layout.sectionSpacing)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatBotHomeCard(palette)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
    }
}
