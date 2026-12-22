import SwiftUI

/// Bot Home routines, approvals, and files. Scrolling and the run confirmation live on this view.
/// GoatBotRoutinesContent is the static body rendered under ImageRenderer.
public struct GoatBotRoutinesAndApprovalsView: View {
    private enum HomeTab: String, CaseIterable {
        case home
        case files
    }

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var selectedTab: HomeTab = .home
    let viewModel: GoatBotFullViewModel
    public init(viewModel: GoatBotFullViewModel) {
        self.viewModel = viewModel
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                homeTabSwitcher
                switch selectedTab {
                case .home:
                    GoatBotRoutinesContent(viewModel: viewModel)
                case .files:
                    GoatBotHomeFilesView(viewModel: viewModel)
                        .padding(.bottom, GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
        .background(palette.screen.color.ignoresSafeArea())
        .scrollContentBackground(.hidden)
        // RN Dialog.confirm is a system alert with Cancel (Dialog.tsx:10-19). A confirmation dialog in this sheet is drawn
        // as a popover without Cancel on iOS 27.
        .goatBotConfirmAlert(
            viewModel.pendingRunConfirmation,
            alert: { $0.localizedAlert(locale: effectiveLocale) },
            onDismiss: { viewModel.cancelRunNow() },
            onConfirm: { confirmation in Task { await viewModel.confirmRunNow(confirmation) } }
        )
        .goatBotConfirmAlert(
            viewModel.routineEdit.pendingDelete,
            alert: \.alert,
            onDismiss: { viewModel.cancelDeleteRoutine() },
            onConfirm: { confirmation in Task { await viewModel.confirmDeleteRoutine(confirmation) } }
        )
        .sheet(
            item: Binding(
                get: { viewModel.presentedBotFilePreview },
                set: { if $0 == nil { viewModel.dismissBotFilePreview() } }
            )
        ) { previewState in
            GoatBotFilePreviewSheet(
                state: previewState,
                onClose: { viewModel.dismissBotFilePreview() },
                onRetry: { Task { await viewModel.openBotFilePreview(previewState.file) } },
                onOpenArtifactViewer: previewState.file.artifactID != nil
                    ? { viewModel.openBotFileInArtifactViewer(previewState.file) }
                    : nil
            )
            .environment(\.goatPalette, palette)
        }
        .task {
            if viewModel.homePhase == .idle {
                viewModel.reloadHome()
            }
        }
        .task(id: filesLoadTaskID) {
            // P1-3: keyed on tab + bot + connectivity so switching bots or reconnecting while on Files always loads.
            if selectedTab == .files {
                await viewModel.loadBotFiles()
            }
        }
    }

    private var filesLoadTaskID: String {
        "\(selectedTab.rawValue)|\(viewModel.bot?.id ?? "")|\(viewModel.bot?.isConnected == true)"
    }

    private var homeTabSwitcher: some View {
        let isKorean = GoatBotHomeL10n.isKorean(effectiveLocale)
        return HStack(spacing: 6) {
            tabPill(tab: .home, label: isKorean ? "홈" : "Home", symbol: "house")
            tabPill(tab: .files, label: isKorean ? "파일" : "Files", symbol: "folder")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.top, 8)
        .padding(.bottom, 4)
    }

    private func tabPill(tab: HomeTab, label: String, symbol: String) -> some View {
        let isSelected = selectedTab == tab
        return Button {
            selectedTab = tab
        } label: {
            HStack(spacing: 6) {
                Image(systemName: symbol)
                    .font(.system(size: 13, weight: .medium))
                    .accessibilityHidden(true)
                Text(label)
                    .font(.subheadline.weight(isSelected ? .semibold : .medium))
            }
            .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
            .frame(maxWidth: .infinity, minHeight: 38)
            .background(isSelected ? palette.primary.color : palette.groupedCard.color, in: Capsule())
            .overlay(
                Capsule().strokeBorder(
                    isSelected ? Color.clear : palette.border.color,
                    lineWidth: GoatTokens.Layout.hairlineWidth
                )
            )
        }
        .buttonStyle(.plain)
    }
}

extension View {
    /// Presents `item` as a system alert built from its GoatBotConfirmAlert. Cancel, or the alert closing any other
    /// way, calls `onDismiss`. The confirm action gets the item it was shown for.
    func goatBotConfirmAlert<Item>(
        _ item: Item?,
        alert: @escaping (Item) -> GoatBotConfirmAlert,
        onDismiss: @escaping () -> Void,
        onConfirm: @escaping (Item) -> Void
    ) -> some View {
        self.alert(
            item.map { alert($0).title } ?? "",
            isPresented: Binding(get: { item != nil }, set: { if !$0 { onDismiss() } }),
            presenting: item
        ) { shown in
            ForEach(Array(alert(shown).actions.enumerated()), id: \.offset) { _, action in
                switch action.role {
                case .cancel:
                    Button(action.title, role: .cancel, action: onDismiss)
                case .destructive:
                    Button(action.title, role: .destructive) { onConfirm(shown) }
                case .standard:
                    Button(action.title) { onConfirm(shown) }
                }
            }
        } message: { shown in
            Text(alert(shown).message)
        }
    }
}

/// Non-scrolling Home body. No scroll view, list, or system switch, so ImageRenderer can draw it.
struct GoatBotRoutinesContent: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if viewModel.bot != nil {
                GoatBotHomeIdentityHeroCard(viewModel: viewModel)
            }
            if showsNeedsYou {
                needsYou
            }
            if viewModel.bot?.isMain == true, let brain = viewModel.parity.live.pool {
                GoatBotPoolPrimaryCardView(viewModel: viewModel, brain: brain)
            }
            GoatBotHomeWorkSectionView(viewModel: viewModel)
            routines
            GoatBotHomeComputersSectionView(viewModel: viewModel)
            channels
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, 8)
        .padding(.bottom, GoatTokens.Layout.screenHorizontalPadding)
    }

    private var showsNeedsYou: Bool {
        !viewModel.approvals.isEmpty || viewModel.bot?.isConnected != true
    }

    private var needsYouTitle: String {
        if viewModel.bot?.isConnected == true {
            return GoatBotHomeL10n.needsYouTitle(count: viewModel.approvals.count, locale: effectiveLocale)
        }
        return GoatBotHomeL10n.needsYouOffline(computer: viewModel.machineLabel, locale: effectiveLocale)
    }

    private var botName: String { viewModel.bot?.name ?? "" }

    private var needsYou: some View {
        VStack(alignment: .leading, spacing: 0) {
            GoatBotSectionHeader(title: needsYouTitle) { EmptyView() }
                .padding(.horizontal, GoatTokens.Layout.cardPadding)
            ForEach(viewModel.approvals) { approval in
                GoatBotApprovalCard(
                    approval: approval,
                    isResponding: viewModel.approvalsInFlight.contains(approval.id),
                    isClosed: viewModel.closedApprovalIDs.contains(approval.id),
                    error: viewModel.approvalErrors[approval.id],
                    onRespond: { decision in
                        Task { await viewModel.respond(to: approval, decision: decision) }
                    }
                )
            }
        }
    }

    private var routines: some View {
        VStack(alignment: .leading, spacing: 0) {
            GoatBotSectionHeader(title: GoatBotHomeL10n.routinesTitle(locale: effectiveLocale)) {
                if viewModel.canDraftRoutine {
                    Button(action: viewModel.newRoutine) {
                        HStack(spacing: 4) {
                            Image(systemName: "repeat")
                                .font(.footnote)
                                .foregroundStyle(palette.icon.color)
                                .accessibilityHidden(true)
                            Text(GoatBotHomeL10n.newRoutine(locale: effectiveLocale))
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                        }
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .bottom)
                    }
                    .buttonStyle(.plain)
                    .layoutPriority(1)
                }
            }
            routineCard
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
    }

    private var routineCard: some View {
        VStack(alignment: .leading, spacing: 0) {
            if viewModel.showsCheckInForm {
                GoatBotCheckInFormView(viewModel: viewModel)
            }
            routineBody
            if viewModel.routines.count > GoatBotRoutineCopy.collapsedCount {
                Button {
                    viewModel.routinesShowAll.toggle()
                } label: {
                    Text(viewModel.routinesShowAll
                         ? GoatBotHomeL10n.showLess(locale: effectiveLocale)
                         : GoatBotHomeL10n.showMore(locale: effectiveLocale))
                        .font(.subheadline)
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
            }
            if viewModel.routinesFootnote != nil {
                let footnote = GoatBotHomeL10n.routinesFootnote(
                    writeRequired: viewModel.routineEdit.access.crud && !viewModel.routineEdit.access.canWrite,
                    locale: effectiveLocale
                )
                Text(footnote)
                    .goatFont(.caption)
                    .lineSpacing(GoatTypography.hangulLineSpacing(for: footnote, locale: effectiveLocale))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 4)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, GoatTokens.Layout.sectionSpacing)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatBotHomeCard(palette)
    }

    @ViewBuilder
    private var routineBody: some View {
        if viewModel.bot?.isConnected != true {
            let offlineText = GoatBotHomeL10n.routinesOffline(botName: botName, locale: effectiveLocale)
            Text(offlineText)
                .font(.subheadline)
                .lineSpacing(GoatTypography.hangulLineSpacing(for: offlineText, locale: effectiveLocale))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
        } else {
            switch viewModel.homePhase {
            case .failed:
                let failedText = GoatBotHomeL10n.routinesLoadFailed(locale: effectiveLocale)
                Button { viewModel.reloadHome() } label: {
                    Text(failedText)
                        .font(.subheadline)
                        .lineSpacing(GoatTypography.hangulLineSpacing(for: failedText, locale: effectiveLocale))
                        .foregroundStyle(palette.danger.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                }
                .buttonStyle(.plain)
            case .loading, .idle:
                Text(GoatBotHomeL10n.loadingRoutines(locale: effectiveLocale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            case .loaded:
                if viewModel.routines.isEmpty {
                    let emptyNextText = GoatBotHomeL10n.routinesEmptyNext(
                        botName: botName,
                        canDraft: viewModel.canDraftRoutine,
                        locale: effectiveLocale
                    )
                    VStack(alignment: .leading, spacing: 2) {
                        Text(GoatBotHomeL10n.noRoutinesTitle(locale: effectiveLocale))
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                        Text(emptyNextText)
                            .font(.subheadline)
                            .lineSpacing(GoatTypography.hangulLineSpacing(for: emptyNextText, locale: effectiveLocale))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.vertical, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    routineRows
                }
            }
        }
    }

    private var routineRows: some View {
        VStack(spacing: 0) {
            ForEach(Array(viewModel.shownRoutines.enumerated()), id: \.element.id) { index, routine in
                if index > 0 {
                    Rectangle()
                        .fill(palette.hairlineColor)
                        .frame(height: GoatTokens.Layout.hairlineWidth)
                        .accessibilityHidden(true)
                }
                GoatBotRoutineRowView(viewModel: viewModel, routine: routine)
            }
        }
    }

    private var channels: some View {
        VStack(alignment: .leading, spacing: 0) {
            GoatBotSectionHeader(title: GoatBotHomeL10n.channelsTitle(locale: effectiveLocale)) { EmptyView() }
            channelsCard
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
    }

    @ViewBuilder
    private var channelsCard: some View {
        VStack(alignment: .leading, spacing: 4) {
            switch viewModel.channels {
            case .legacySlack(let status):
                let statusText = GoatBotHomeL10n.legacySlackStatus(status, locale: effectiveLocale)
                let chipLabel = status.isConfigured
                    ? (GoatBotHomeL10n.isKorean(effectiveLocale) ? "Slack 관리" : "Manage Slack")
                    : (GoatBotHomeL10n.isKorean(effectiveLocale) ? "Slack 연결" : "Connect Slack")
                channelSummary(
                    marks: GoatBotChannelIconBadge(kind: .slack),
                    title: GoatBotChannelKind.slack.label,
                    status: statusText,
                    accessibility: "Slack, " + statusText,
                    chip: chipLabel
                )
            default:
                let titleText = GoatBotHomeL10n.channelsTitle(locale: effectiveLocale)
                let statusText = GoatBotHomeL10n.channelsStatus(viewModel.channels, locale: effectiveLocale)
                let chipLabel = goatBotChannelsHasAny(viewModel.channels)
                    ? GoatBotHomeL10n.manageAction(locale: effectiveLocale)
                    : GoatBotHomeL10n.connectAction(locale: effectiveLocale)
                channelSummary(
                    marks: HStack(spacing: 6) {
                        ForEach(GoatBotChannelKind.allCases, id: \.self) { kind in
                            GoatBotChannelIconBadge(kind: kind)
                        }
                    },
                    title: titleText,
                    status: statusText,
                    accessibility: "\(titleText), \(statusText)",
                    chip: chipLabel
                )
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, GoatTokens.Layout.sectionSpacing)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatBotHomeCard(palette)
    }

    private func channelSummary<Marks: View>(
        marks: Marks,
        title: String,
        status: String,
        accessibility: String,
        chip: String
    ) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .center, spacing: 12) {
                marks
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Text(status)
                        .font(.subheadline)
                        .lineSpacing(GoatTypography.hangulLineSpacing(for: status, locale: effectiveLocale))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(accessibility)
            if viewModel.showsChannelsAction {
                GoatBotActionChip(label: chip) { viewModel.openChannels() }
            }
        }
    }
}

/// 44pt section header. The 13pt medium muted title sits 8pt above its card.
private struct GoatBotSectionHeader<Trailing: View>: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let trailing: () -> Trailing

    init(title: String, @ViewBuilder trailing: @escaping () -> Trailing) {
        self.title = title
        self.trailing = trailing
    }

    var body: some View {
        HStack(alignment: .bottom, spacing: 12) {
            Text(title)
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
            trailing()
        }
        .frame(minHeight: GoatBotFullMetrics.homeSectionHeaderHeight, alignment: .bottom)
        .padding(.bottom, 8)
        .padding(.horizontal, 4)
    }
}

/// Clean monochrome SF Symbol channel badge (replaces raw S/D/T text letter boxes).
private struct GoatBotChannelIconBadge: View {
    @Environment(\.goatPalette) private var palette
    let kind: GoatBotChannelKind

    private var symbolName: String {
        switch kind {
        case .slack: return "number"
        case .discord: return "headphones"
        case .telegram: return "paperplane.fill"
        }
    }

    var body: some View {
        Image(systemName: symbolName)
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(palette.icon.color)
            .frame(width: 24, height: 24)
            .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
            )
            .accessibilityHidden(true)
    }
}
