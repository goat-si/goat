import SwiftUI

// Wave 12E-iOS decision inbox. The host pushes this view inside its NavigationStack
// (RN SettingsDecisionInbox from InboxTabScreen). This view does not wrap another NavigationStack.
// Visible controls follow SettingsDecisionInboxRouteScreen: no search, no filter chips
// and no open-thread button. Every string comes from DecisionHistoryRules.

public struct DecisionHistoryScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: DecisionHistoryViewModel
    /// Nil hides Pair machine (its Add Environment destination is not registered yet).
    private let onPairMachine: (() -> Void)?

    public init(viewModel: DecisionHistoryViewModel, onPairMachine: (() -> Void)? = nil) {
        self.viewModel = viewModel
        self.onPairMachine = onPairMachine
    }

    public var body: some View {
        ScrollView {
            DecisionHistoryContent(viewModel: viewModel, onPairMachine: onPairMachine)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle(DecisionHistoryRules.title)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .task {
            await viewModel.load()
        }
    }
}

/// The decision inbox body. It has no `ScrollView` or `TextField`, so `ImageRenderer` can draw it.
public struct DecisionHistoryContent: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: DecisionHistoryViewModel
    private let onPairMachine: (() -> Void)?

    public init(viewModel: DecisionHistoryViewModel, onPairMachine: (() -> Void)? = nil) {
        self.viewModel = viewModel
        self.onPairMachine = onPairMachine
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            switch viewModel.screenState {
            case .loadingTargets:
                loadingBlock
            case .unpaired:
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    Text(DecisionHistoryRules.unpairedMessage)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                    if let onPairMachine {
                        GoatPrimaryButton(DecisionHistoryRules.pairMachineTitle, isFullWidth: true, action: onPairMachine)
                    }
                }
            case .disconnected:
                Text(DecisionHistoryRules.disconnectedMessage)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            case .environments(let environments):
                Text(DecisionHistoryRules.intro)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                GoatSecondaryButton(
                    DecisionHistoryRules.toggleTitle(includeClosed: viewModel.includeClosed),
                    isFullWidth: true
                ) {
                    Task { await viewModel.toggleIncludeClosed() }
                }
                ForEach(environments) { environment in
                    environmentCard(environment)
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, GoatTokens.Layout.sectionSpacing)
        .frame(maxWidth: .infinity, alignment: .leading)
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
        return VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            Text(environment.label)
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
                .accessibilityAddTraits(.isHeader)
            GoatSecondaryButton(
                DecisionHistoryRules.refreshTitle,
                isFullWidth: true,
                isDisabled: section.isPending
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
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(palette.foreground.color)
                        Text(DecisionHistoryRules.emptyDetail(includeClosed: viewModel.includeClosed))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                } else {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(page.items.enumerated()), id: \.offset) { index, item in
                            if index > 0 {
                                Rectangle()
                                    .fill(palette.hairlineColor)
                                    .frame(height: GoatTokens.Layout.hairlineWidth)
                            }
                            decisionRow(item)
                        }
                    }
                }
                if page.truncated {
                    Text(DecisionHistoryRules.truncatedMessage)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            } else if section.errorMessage == nil {
                loadingBlock
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private func decisionRow(_ item: DecisionHistoryItem) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(item.title)
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)
            Text(item.context)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            Text(DecisionHistoryRules.statusLine(item))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            ForEach(item.pendingQuestions) { question in
                VStack(alignment: .leading, spacing: 4) {
                    Text(question.question)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize(horizontal: false, vertical: true)
                    ForEach(Array(question.options.enumerated()), id: \.offset) { _, option in
                        Text(DecisionHistoryRules.questionOptionLine(option))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.top, 4)
            }
            if DecisionHistoryRules.showsOptions(item) {
                ForEach(item.options) { option in
                    Text(DecisionHistoryRules.optionLine(option, recommendedOptionID: item.recommendedOptionID))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if let answered = DecisionHistoryRules.answeredLine(item) {
                Text(answered)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let expires = DecisionHistoryRules.expiresLine(item) {
                Text(expires)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(.vertical, GoatTokens.Layout.sectionSpacing)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func dangerLine(_ text: String) -> some View {
        Text(text)
            .font(GoatTokens.Typography.caption)
            .foregroundStyle(palette.danger.color)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}
