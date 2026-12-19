import SwiftUI

/// Presented developer surface sheet owning its ViewModel identity for the full sheet lifetime
/// so parent re-renders (e.g., 120Hz thread streaming) never reset or freeze an open sheet.
public enum ThreadDevSurfaceSheet: Identifiable {
    case diff(DiffViewerViewModel)
    case files(FilesBrowserViewModel)
    case terminal(TerminalViewModel)
    case pullRequests(PullRequestsViewModel)

    public var id: String {
        switch self {
        case .diff(let vm): return "diff-\(ObjectIdentifier(vm))"
        case .files(let vm): return "files-\(ObjectIdentifier(vm))"
        case .terminal(let vm): return "terminal-\(ObjectIdentifier(vm))"
        case .pullRequests(let vm): return "prs-\(ObjectIdentifier(vm))"
        }
    }
}

/// 120Hz bottom-anchored Thread Detail surface using `ScrollView` + `LazyVStack` +
/// `.defaultScrollAnchor(.bottom)` + `.scrollPosition(id:anchor:.bottom)` +
/// `.onScrollGeometryChange` + `.onScrollPhaseChange` (zero `List`, zero `scaleY: -1`).
public struct ThreadDetailView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ThreadDetailViewModel
    @State private var scrolledMessageID: String?
    @State private var activeDevSheet: ThreadDevSurfaceSheet?
    @State private var pendingSheetAfterDismiss: ThreadDevSurfaceSheet?

    public init(viewModel: ThreadDetailViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        VStack(spacing: 0) {
            devSurfaceToolbarStrip
            Divider().overlay(palette.border.color)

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
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color.ignoresSafeArea())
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
        .sheet(
            item: $activeDevSheet,
            onDismiss: {
                if let next = pendingSheetAfterDismiss {
                    pendingSheetAfterDismiss = nil
                    activeDevSheet = next
                }
            }
        ) { sheet in
            devSurfaceSheetContent(for: sheet)
                .environment(\.goatPalette, palette)
        }
        .task(id: viewModel.loadTaskKey) {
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

    private var devSurfaceToolbarStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                devToolButton(title: "Diff", symbol: "doc.text.magnifyingglass") {
                    activeDevSheet = .diff(
                        DiffViewerViewModel(
                            threadID: viewModel.threadID,
                            initialScope: .workingTree,
                            client: viewModel.client
                        )
                    )
                }
                devToolButton(title: "Files", symbol: "folder") {
                    activeDevSheet = .files(
                        FilesBrowserViewModel(
                            threadID: viewModel.threadID,
                            client: viewModel.client
                        )
                    )
                }
                devToolButton(title: "Terminal", symbol: "terminal") {
                    activeDevSheet = .terminal(
                        TerminalViewModel(
                            threadID: viewModel.threadID,
                            client: viewModel.client
                        )
                    )
                }
                devToolButton(title: "PRs", symbol: "arrow.triangle.pull") {
                    activeDevSheet = .pullRequests(
                        PullRequestsViewModel(client: viewModel.client)
                    )
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 6)
        }
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
    }

    private func devToolButton(title: String, symbol: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                Image(systemName: symbol)
                    .font(.system(size: 13, weight: .medium))
                Text(title)
                    .font(GoatTokens.Typography.pill)
            }
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 12)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.groupedCard.color)
            .clipShape(Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Open \(title)")
    }

    @ViewBuilder
    private func devSurfaceSheetContent(for sheet: ThreadDevSurfaceSheet) -> some View {
        switch sheet {
        case .diff(let vm):
            DiffViewerView(viewModel: vm)
        case .files(let vm):
            FilesBrowserView(viewModel: vm)
        case .terminal(let vm):
            TerminalView(viewModel: vm)
        case .pullRequests(let vm):
            PullRequestsView(
                viewModel: vm,
                onJumpToDiff: { _ in
                    pendingSheetAfterDismiss = .diff(
                        DiffViewerViewModel(
                            threadID: viewModel.threadID,
                            initialScope: .branchBase,
                            client: viewModel.client
                        )
                    )
                }
            )
        }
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
                            let askDecisionID = message.askRequest?.decisionID ?? message.id
                            ThreadMessageCardView(
                                message: message,
                                streamingTail: message.isStreaming ? viewModel.streamingTail : nil,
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
