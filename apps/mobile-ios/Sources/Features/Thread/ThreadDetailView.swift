import SwiftUI

/// 120Hz bottom-anchored Thread Detail surface using `ScrollView` + `LazyVStack` +
/// `.defaultScrollAnchor(.bottom)` + `.scrollPosition(id:anchor:.bottom)` +
/// `.onScrollGeometryChange` + `.onScrollPhaseChange` (zero `List`, zero `scaleY: -1`).
public struct ThreadDetailView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ThreadDetailViewModel
    @State private var scrolledMessageID: String?

    public init(viewModel: ThreadDetailViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        VStack(spacing: 0) {
            ZStack(alignment: .bottomTrailing) {
                feedBody

                if !viewModel.scrollState.isPinnedToBottom && !viewModel.messages.isEmpty {
                    JumpToBottomPill(unreadCount: viewModel.scrollState.unreadWhileDetachedCount) {
                        scrolledMessageID = viewModel.messages.last?.id
                        viewModel.markJumpedToBottom()
                    }
                    .padding(.trailing, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.bottom, 12)
                }
            }

            Divider().overlay(palette.border.color)

            ThreadComposerBarView(viewModel: viewModel) {
                scrolledMessageID = viewModel.messages.last?.id
                viewModel.markJumpedToBottom()
            }
        }
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle(navigationTitle)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .sheet(isPresented: $viewModel.isModelPickerPresented) {
            ComposerModelPickerSheet(
                models: viewModel.availableModels,
                currentConfig: viewModel.composerConfig
            ) { updated in
                Task { await viewModel.updateComposerConfiguration(updated) }
            }
            .environment(\.goatPalette, palette)
        }
        .task(id: viewModel.threadID) {
            await viewModel.load()
            scrolledMessageID = viewModel.messages.last?.id
            viewModel.markJumpedToBottom()
        }
    }

    private var navigationTitle: String {
        if case .loaded(let detail) = viewModel.loadState {
            return detail.summary.title
        }
        return "Thread"
    }

    @ViewBuilder
    private var feedBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading conversation", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load thread",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded(let detail):
            if detail.messages.isEmpty {
                GoatEmptyStateView(
                    symbolName: "bubble.left.and.bubble.right",
                    title: "Start the conversation",
                    subtitle: "Type a message, @mention an agent, or run a /slash command below."
                )
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 12) {
                        ForEach(detail.messages) { message in
                            let liveOverride: String? = (message.id == viewModel.streamingTailMessageID)
                                ? viewModel.streamingTailText
                                : nil
                            let askDecisionID = message.askRequest?.decisionID ?? message.id
                            ThreadMessageCardView(
                                message: message,
                                liveStreamOverrideText: liveOverride,
                                askDraftText: Binding(
                                    get: { viewModel.inlineAskDrafts[askDecisionID] ?? "" },
                                    set: { viewModel.inlineAskDrafts[askDecisionID] = $0 }
                                ),
                                onResolveApproval: { decisionID, action in
                                    Task { await viewModel.resolveInlineApproval(decisionID: decisionID, action: action) }
                                },
                                onAnswerAsk: { decisionID, answer in
                                    Task { await viewModel.answerInlineAsk(decisionID: decisionID, answer: answer) }
                                }
                            )
                            .id(message.id)
                        }
                    }
                    .scrollTargetLayout()
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
                .defaultScrollAnchor(.bottom)
                .scrollPosition(id: $scrolledMessageID, anchor: .bottom)
                .scrollDismissesKeyboard(.interactively)
                .onScrollGeometryChange(for: Bool.self) { geometry in
                    let bottomOffset = geometry.contentOffset.y + geometry.containerSize.height
                    let threshold = max(0, geometry.contentSize.height - 48)
                    return bottomOffset >= threshold
                } action: { _, isNearBottom in
                    viewModel.updateScrollPinnedToBottom(isNearBottom)
                }
                .onScrollPhaseChange { _, newPhase in
                    viewModel.updateScrollDragging(newPhase == .interacting)
                }
                .onChange(of: detail.messages.last?.id) { _, newLastID in
                    if viewModel.scrollState.isPinnedToBottom, let newLastID {
                        scrolledMessageID = newLastID
                    }
                }
            }
        }
    }
}
