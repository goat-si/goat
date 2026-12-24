import SwiftUI

// Wave 12E-iOS decision inbox. The host pushes this view inside its NavigationStack
// (RN SettingsDecisionInbox from InboxTabScreen). This view does not wrap another NavigationStack.
// Visible controls follow SettingsDecisionInboxRouteScreen (no search or filter chips); when
// `onOpenThread` is supplied, rows with a resolved thread ref can be tapped to open their source thread.
// Every label string comes from DecisionHistoryRules.

public struct DecisionHistoryScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: DecisionHistoryViewModel
    /// Nil hides Pair machine (its Add Environment destination is not registered yet).
    private let onPairMachine: (() -> Void)?
    /// Optional tap-to-open source thread callback for decision rows with a resolved thread ref.
    private let onOpenThread: ((String, String?) -> Void)?
    /// Reload trigger keyed on machine connection statuses so offline->online transitions reload targets.
    private let reloadTrigger: String
    /// Where links in a decision's words lead. Nil sends a linked thread to onOpenThread.
    var links: (@MainActor (DecisionHistoryThreadLookup.ThreadRef) -> InboxMarkdownLinks)?

    public init(
        viewModel: DecisionHistoryViewModel,
        onPairMachine: (() -> Void)? = nil,
        onOpenThread: ((String, String?) -> Void)? = nil,
        reloadTrigger: String = ""
    ) {
        self.viewModel = viewModel
        self.onPairMachine = onPairMachine
        self.onOpenThread = onOpenThread
        self.reloadTrigger = reloadTrigger
    }

    public var body: some View {
        ScrollView {
            DecisionHistoryContent(
                viewModel: viewModel,
                onPairMachine: onPairMachine,
                onOpenThread: onOpenThread,
                links: links
            )
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(
            MobileFeatureL10n.string(
                .inboxDecisionHistory,
                locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            )
        )
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .task(id: reloadTrigger) {
            await viewModel.load()
        }
    }
}

/// The decision inbox body. It has no `ScrollView` or `TextField`, so `ImageRenderer` can draw it.
public struct DecisionHistoryContent: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: DecisionHistoryViewModel
    private let onPairMachine: (() -> Void)?
    private let onOpenThread: ((String, String?) -> Void)?
    private let links: (@MainActor (DecisionHistoryThreadLookup.ThreadRef) -> InboxMarkdownLinks)?

    public init(
        viewModel: DecisionHistoryViewModel,
        onPairMachine: (() -> Void)? = nil,
        onOpenThread: ((String, String?) -> Void)? = nil
    ) {
        self.init(viewModel: viewModel, onPairMachine: onPairMachine, onOpenThread: onOpenThread, links: nil)
    }

    init(
        viewModel: DecisionHistoryViewModel,
        onPairMachine: (() -> Void)?,
        onOpenThread: ((String, String?) -> Void)?,
        links: (@MainActor (DecisionHistoryThreadLookup.ThreadRef) -> InboxMarkdownLinks)?
    ) {
        self.links = links
        self.viewModel = viewModel
        self.onPairMachine = onPairMachine
        self.onOpenThread = onOpenThread
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            switch viewModel.screenState {
            case .loadingTargets:
                loadingBlock
            case .unpaired:
                VStack(alignment: .leading, spacing: 12) {
                    Text(DecisionHistoryRules.unpairedMessage)
                        .font(.system(size: 16))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                    if let onPairMachine {
                        compactPillButton(DecisionHistoryRules.pairMachineTitle, action: onPairMachine)
                    }
                }
            case .disconnected:
                Text(DecisionHistoryRules.disconnectedMessage)
                    .font(.system(size: 16))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            case .environments(let environments):
                Text(DecisionHistoryRules.intro)
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                compactPillButton(
                    DecisionHistoryRules.toggleTitle(includeClosed: viewModel.includeClosed)
                ) {
                    Task { await viewModel.toggleIncludeClosed() }
                }
                ForEach(environments) { environment in
                    environmentCard(environment)
                }
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 16)
        .padding(.bottom, 36)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func compactPillButton(
        _ title: String,
        isDisabled: Bool = false,
        onCard: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        let fill: Color = if onCard {
            RNWorkspaceSurfaces.isDark(palette) ? palette.recessedTray.color : palette.groupedCard.color
        } else {
            RNWorkspaceSurfaces.isDark(palette) ? palette.groupedCard.color : palette.card.color.opacity(0.55)
        }
        return Button(action: action) {
            Text(title)
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 16)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(fill, in: Capsule(style: .continuous))
                .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isDisabled)
        .opacity(isDisabled ? 0.5 : 1)
    }

    private var loadingBlock: some View {
        VStack(alignment: .leading, spacing: 10) {
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(palette.groupedCard.color)
                .frame(width: 180, height: 14)
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(palette.groupedCard.color)
                .frame(maxWidth: .infinity)
                .frame(height: 12)
            Text(DecisionHistoryRules.loadingMessage)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(DecisionHistoryRules.loadingMessage)
    }

    private func environmentCard(_ environment: DecisionHistoryEnvironment) -> some View {
        let section = viewModel.section(for: environment.id)
        return VStack(alignment: .leading, spacing: 8) {
            Text(environment.label)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 4)
                .accessibilityAddTraits(.isHeader)

            VStack(alignment: .leading, spacing: 12) {
                compactPillButton(
                    DecisionHistoryRules.refreshTitle,
                    isDisabled: section.isPending,
                    onCard: true
                ) {
                    Task { await viewModel.refresh(environmentID: environment.id) }
                }
                if let error = section.errorMessage {
                    dangerLine(error)
                }
                if section.page == nil, let error = section.errorMessage, error != DecisionHistoryRules.loadErrorFallback {
                    dangerLine(DecisionHistoryRules.loadErrorFallback)
                }
                if let page = section.page {
                    ForEach(Array(page.unavailableHosts.enumerated()), id: \.offset) { _, failure in
                        dangerLine(DecisionHistoryRules.unavailableHostLine(failure))
                    }
                    if page.items.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(DecisionHistoryRules.emptyTitle(includeClosed: viewModel.includeClosed))
                                .font(.system(size: 16, weight: .medium))
                                .foregroundStyle(palette.foreground.color)
                            Text(DecisionHistoryRules.emptyDetail(includeClosed: viewModel.includeClosed))
                                .font(.system(size: 14))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .padding(.vertical, 4)
                    } else {
                        VStack(alignment: .leading, spacing: 12) {
                            ForEach(Array(page.items.enumerated()), id: \.offset) { _, item in
                                Rectangle()
                                    .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                                    .frame(height: GoatTokens.Layout.hairlineWidth)
                                decisionRow(item, environmentID: environment.id)
                            }
                        }
                    }
                    if page.truncated {
                        Text(DecisionHistoryRules.truncatedMessage)
                            .font(.system(size: 14))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                } else if section.errorMessage == nil {
                    loadingBlock
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RNWorkspaceSurfaces.cardAlt(for: palette),
                in: RoundedRectangle(cornerRadius: 24, style: .continuous)
            )
        }
    }

    @ViewBuilder
    private func decisionRow(_ item: DecisionHistoryItem, environmentID: String) -> some View {
        let source = DecisionHistoryThreadLookup.resolveThreadRef(for: item, fallbackEnvironmentID: environmentID)
        let open: (() -> Void)? = source.flatMap { ref in onOpenThread.map { openThread in { openThread(ref.threadID, ref.machineID) } } }
        let textLinks = textLinks(source ?? .init(threadID: "", machineID: environmentID))
        let row = VStack(alignment: .leading, spacing: 4) {
            title(item.title, open: open)
            InboxMarkdownText(markdown: item.context, isMuted: true, links: textLinks)
            Text(DecisionHistoryRules.statusLine(item))
                .font(.system(size: 14))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            ForEach(item.pendingQuestions) { question in
                VStack(alignment: .leading, spacing: 4) {
                    InboxMarkdownText(markdown: question.question, links: textLinks)
                    ForEach(Array(question.options.enumerated()), id: \.offset) { _, option in
                        Text(DecisionHistoryRules.questionOptionLine(option))
                            .font(.system(size: 14))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.top, 4)
            }
            if DecisionHistoryRules.showsOptions(item) {
                ForEach(item.options) { option in
                    Text(DecisionHistoryRules.optionLine(option, recommendedOptionID: item.recommendedOptionID))
                        .font(.system(size: 14))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if let answered = DecisionHistoryRules.answeredLine(item) {
                Text(answered)
                    .font(.system(size: 16))
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let expires = DecisionHistoryRules.expiresLine(item) {
                Text(expires)
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)

        // A button around the row would take the taps on its links, so the title is the button and the rest of the row opens too.
        if let open {
            row.contentShape(Rectangle()).onTapGesture(perform: open)
        } else {
            row
        }
    }

    @ViewBuilder
    private func title(_ text: String, open: (() -> Void)?) -> some View {
        let label = Text(text)
            .font(.system(size: 18, weight: .semibold))
            .foregroundStyle(palette.foreground.color)
            .fixedSize(horizontal: false, vertical: true)
        if let open {
            Button(action: open) {
                HStack(alignment: .top, spacing: 10) {
                    label.frame(maxWidth: .infinity, alignment: .leading)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .padding(.top, 6)
                        .accessibilityHidden(true)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint(GoatL10n.sourceText("Opens source thread"))
        } else {
            label
        }
    }

    private func textLinks(_ source: DecisionHistoryThreadLookup.ThreadRef) -> InboxMarkdownLinks {
        links?(source) ?? InboxMarkdownLinks(openThread: { onOpenThread?($0, source.machineID) })
    }

    private func dangerLine(_ text: String) -> some View {
        Text(text)
            .font(GoatTokens.Typography.caption)
            .foregroundStyle(palette.danger.color)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}
