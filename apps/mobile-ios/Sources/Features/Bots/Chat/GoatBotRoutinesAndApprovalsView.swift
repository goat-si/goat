import SwiftUI

/// Bot Home routines and approvals. Scrolling and the run confirmation live on this view.
/// GoatBotRoutinesContent is the static body rendered under ImageRenderer.
public struct GoatBotRoutinesAndApprovalsView: View {
    @Environment(\.goatPalette) private var palette
    let viewModel: GoatBotFullViewModel
    public init(viewModel: GoatBotFullViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        ScrollView {
            GoatBotRoutinesContent(viewModel: viewModel)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .scrollContentBackground(.hidden)
        // RN Dialog.confirm is a system alert with Cancel (Dialog.tsx:10-19). A confirmation dialog in this sheet is drawn
        // as a popover without Cancel on iOS 27.
        .goatBotConfirmAlert(
            viewModel.pendingRunConfirmation,
            alert: \.alert,
            onDismiss: { viewModel.cancelRunNow() },
            onConfirm: { confirmation in Task { await viewModel.confirmRunNow(confirmation) } }
        )
        .goatBotConfirmAlert(
            viewModel.routineEdit.pendingDelete,
            alert: \.alert,
            onDismiss: { viewModel.cancelDeleteRoutine() },
            onConfirm: { confirmation in Task { await viewModel.confirmDeleteRoutine(confirmation) } }
        )
        .task {
            if viewModel.homePhase == .idle {
                viewModel.reloadHome()
            }
        }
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
            if showsNeedsYou {
                needsYou
            }
            routines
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
            return GoatBotNeedsYouCopy.title(count: viewModel.approvals.count)
        }
        return GoatBotNeedsYouCopy.offline(computer: viewModel.machineLabel)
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
            GoatBotSectionHeader(title: GoatBotRoutineCopy.sectionTitle) {
                if viewModel.canDraftRoutine {
                    Button(action: viewModel.newRoutine) {
                        HStack(spacing: 4) {
                            Image(systemName: "repeat")
                                .font(.footnote)
                                .foregroundStyle(palette.icon.color)
                                .accessibilityHidden(true)
                            Text(GoatBotRoutineCopy.newRoutine)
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
                    Text(viewModel.routinesShowAll ? GoatBotRoutineCopy.showLess : GoatBotRoutineCopy.showMore)
                        .font(.subheadline)
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
            }
            if let footnote = viewModel.routinesFootnote {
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
            let offlineText = GoatBotRoutineCopy.offline(botName: botName)
            Text(offlineText)
                .font(.subheadline)
                .lineSpacing(GoatTypography.hangulLineSpacing(for: offlineText, locale: effectiveLocale))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
        } else {
            switch viewModel.homePhase {
            case .failed:
                Button { viewModel.reloadHome() } label: {
                    Text(GoatBotRoutineCopy.loadFailed)
                        .font(.subheadline)
                        .lineSpacing(GoatTypography.hangulLineSpacing(for: GoatBotRoutineCopy.loadFailed, locale: effectiveLocale))
                        .foregroundStyle(palette.danger.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                }
                .buttonStyle(.plain)
            case .loading, .idle:
                Text(GoatBotRoutineCopy.loading)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            case .loaded:
                if viewModel.routines.isEmpty {
                    let emptyNextText = GoatBotRoutineCopy.emptyNext(botName: botName, canDraft: viewModel.canDraftRoutine)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(GoatBotRoutineCopy.emptyTitle)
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
            GoatBotSectionHeader(title: "Channels") { EmptyView() }
            channelsCard
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
    }

    @ViewBuilder
    private var channelsCard: some View {
        VStack(alignment: .leading, spacing: 4) {
            switch viewModel.channels {
            case .legacySlack(let status):
                channelSummary(
                    marks: GoatBotMonogram(letter: GoatBotChannelKind.slack.monogram),
                    title: GoatBotChannelKind.slack.label,
                    status: status.label,
                    accessibility: "Slack, " + status.label,
                    chip: status.isConfigured ? "Manage Slack" : "Connect Slack"
                )
            default:
                channelSummary(
                    marks: HStack(spacing: 6) {
                        ForEach(GoatBotChannelKind.allCases, id: \.self) { kind in
                            GoatBotMonogram(letter: kind.monogram)
                        }
                    },
                    title: "Channels",
                    status: goatBotChannelsStatusText(viewModel.channels),
                    accessibility: "Channels, " + goatBotChannelsStatusText(viewModel.channels),
                    chip: goatBotChannelsHasAny(viewModel.channels) ? "Manage" : "Connect"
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

/// Monochrome letter tile. Brand colours stay off this sheet.
private struct GoatBotMonogram: View {
    @Environment(\.goatPalette) private var palette
    let letter: String

    var body: some View {
        Text(letter)
            .font(.system(size: GoatTypography.minimumPointSize, weight: .semibold))
            .foregroundStyle(palette.foreground.color)
            .frame(width: 20, height: 20)
            .overlay(
                RoundedRectangle(cornerRadius: 5, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
            )
            .accessibilityHidden(true)
    }
}
