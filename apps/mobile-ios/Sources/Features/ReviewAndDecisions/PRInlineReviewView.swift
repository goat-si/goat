import SwiftUI

// Wave 12E-iOS inline pull-request review screen. The host pushes this view inside its NavigationStack
// (RN PullRequestFile, DETAIL_HEADER_OPTIONS). This view does not wrap another NavigationStack.
// The diff body lives in PRInlineReviewDiffContent.
// Load failure matches PullRequestReadStatus (PullRequestPresentation.tsx:26-31): a title, the error
// as detail when it is non-empty, and pull-to-refresh instead of a retry button.

public struct PRInlineReviewView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: PRInlineReviewViewModel

    public init(viewModel: PRInlineReviewViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        stage
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(navigationTitle)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                if viewModel.submitEntryTitle != nil {
                    ToolbarItem(placement: .primaryAction) {
                        submitMenu
                    }
                }
            }
            .sheet(isPresented: composerPresented) {
                PRInlineCommentEditorSheet(viewModel: viewModel)
            }
            .navigationDestination(isPresented: discussionPresented) {
                PRInlineDiscussionScreen(viewModel: viewModel)
            }
            .sheet(isPresented: $viewModel.isSubmitSheetPresented) {
                PRInlineSubmitSheet(viewModel: viewModel)
            }
            .task {
                await viewModel.load()
            }
    }

    /// RN header uses `#number` (PullRequestRouteScreen.tsx headerBaseLabel).
    private var navigationTitle: String {
        guard viewModel.loadState == .loaded, let context = viewModel.context else { return "" }
        return "#\(context.number)"
    }

    private var composerPresented: Binding<Bool> {
        Binding(
            get: { viewModel.composer != nil },
            set: { presented in
                if !presented {
                    viewModel.cancelComposer()
                }
            }
        )
    }

    private var discussionPresented: Binding<Bool> {
        Binding(
            get: { viewModel.openDiscussionID != nil },
            set: { presented in
                if !presented {
                    viewModel.closeDiscussion()
                }
            }
        )
    }

    @ViewBuilder
    private var stage: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            ProgressView()
                .tint(palette.primary.color)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed(let message):
            loadFailure(message)
        case .loaded:
            loadedColumn
        }
    }

    /// Title plus the provider error when it is non-empty. No retry button: the scroll view pulls to refresh.
    private func loadFailure(_ message: String) -> some View {
        ScrollView {
            VStack(spacing: GoatTokens.Layout.sectionSpacing) {
                Text(PRReviewRules.loadErrorTitle(changeRequestSingular: viewModel.permissions.changeRequestSingular))
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                if !message.isEmpty {
                    Text(message)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
            .frame(maxWidth: 310)
            .frame(maxWidth: .infinity)
            .containerRelativeFrame(.vertical)
        }
        .refreshable {
            await viewModel.load()
        }
    }

    private var loadedColumn: some View {
        VStack(spacing: 0) {
            if let context = viewModel.context {
                VStack(alignment: .leading, spacing: 2) {
                    Text(context.title)
                        .font(GoatTokens.Typography.headerTitle)
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize(horizontal: false, vertical: true)
                    // RN joins the number with a middle dot (PullRequestRouteScreen.tsx headerBaseLabel).
                    Text(PullRequestNumberFormatting.targetSubtitle(number: context.number, repository: context.repository))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, GoatTokens.Layout.sectionSpacing)
            }
            if viewModel.replacingDraftID != nil {
                replacingDraftCaption
            }
            if let refreshError = viewModel.refreshError {
                refreshFailureBanner(refreshError)
            }
            ScrollView {
                PRInlineReviewDiffContent(viewModel: viewModel)
            }
            .refreshable {
                await viewModel.load()
            }
            if !viewModel.draft.comments.isEmpty, let title = viewModel.submitEntryTitle {
                submitEntry(title)
            }
        }
    }

    /// Muted caption above the diff (PullRequestRouteScreen.tsx:1161-1165). Not floating chrome.
    private var replacingDraftCaption: some View {
        Text(PRReviewRules.replacingDraftBanner)
            .font(GoatTokens.Typography.caption)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 8)
    }

    /// Refresh failure over the loaded diff (PullRequestReadStatus, PullRequestPresentation.tsx:26-31).
    /// Opaque caption, not floating chrome. An empty provider message still shows the title.
    private func refreshFailureBanner(_ message: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(PRReviewRules.loadErrorTitle(changeRequestSingular: viewModel.permissions.changeRequestSingular))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.danger.color)
                .fixedSize(horizontal: false, vertical: true)
            if !message.isEmpty {
                Text(message)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
        .background(palette.screen.color)
        .accessibilityElement(children: .combine)
    }

    private func submitEntry(_ title: String) -> some View {
        GoatPrimaryButton(title, isFullWidth: true) {
            viewModel.presentSubmitSheet()
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, GoatTokens.Layout.sectionSpacing)
        .reviewFloatingGlass(cornerRadius: GoatTokens.Radius.floatingDock)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, GoatTokens.Layout.sectionSpacing)
    }

    private var submitMenu: some View {
        Menu {
            Button {
                viewModel.presentSubmitSheet()
            } label: {
                Label(PRReviewRules.submitSheetTitle, systemImage: "text.bubble")
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .semibold))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .accessibilityLabel(PRReviewRules.submitSheetTitle)
    }
}
