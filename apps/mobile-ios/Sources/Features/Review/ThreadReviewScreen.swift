import SwiftUI

/// Native iOS port of RN `ReviewSheet` (`apps/mobile/src/features/review/ReviewSheet.tsx`).
/// Pushed screen (no Done button, U5-01) with section menu, hide-test-files filter, Changed files
/// pane/sheet, Git controls menu, pull-to-refresh, and tap/long-press comment selection.
public struct ThreadReviewScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.openURL) private var openURL
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    @State private var viewModel: ThreadReviewViewModel
    @State private var isStandaloneCommentSheetPresented = false

    public init(
        thread: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        preferences: SettingsPreferences = .app
    ) {
        _viewModel = State(
            initialValue: ThreadReviewViewModel(
                thread: thread,
                client: client,
                preferences: preferences
            )
        )
    }

    init(viewModel: ThreadReviewViewModel) {
        _viewModel = State(initialValue: viewModel)
    }

    private var isRegularWidth: Bool {
        horizontalSizeClass == .regular
    }

    private var compactChangedFilesPresented: Binding<Bool> {
        Binding(
            get: { !isRegularWidth && viewModel.isChangedFilesPresented && viewModel.showChangedFilesToggle },
            set: { newValue in
                if !isRegularWidth {
                    viewModel.isChangedFilesPresented = newValue
                }
            }
        )
    }

    public var body: some View {
        HStack(spacing: 0) {
            mainPane

            if isRegularWidth && viewModel.isChangedFilesPresented && viewModel.showChangedFilesToggle {
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(width: GoatTokens.Layout.hairlineWidth)

                ThreadReviewFileNavigatorView(
                    files: viewModel.visibleFiles,
                    selectedFileID: viewModel.selectedFileID,
                    showsHeader: true,
                    onSelectFile: { viewModel.selectFile($0) }
                )
                .frame(width: 280)
            }
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .modifier(ReviewNavigationHeaderModifier(title: viewModel.headerTitle, subtitle: viewModel.headerSubtitle))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            toolbarContent
        }
        .sheet(isPresented: compactChangedFilesPresented) {
            ThreadReviewFileNavigatorView(
                files: viewModel.visibleFiles,
                selectedFileID: viewModel.selectedFileID,
                showsHeader: true,
                onSelectFile: { fileID in
                    viewModel.selectFile(fileID)
                    viewModel.isChangedFilesPresented = false
                }
            )
            .environment(\.goatPalette, palette)
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
        }
        .sheet(isPresented: $isStandaloneCommentSheetPresented) {
            ThreadReviewCommentSheet(
                thread: viewModel.thread,
                client: viewModel.client,
                commentStore: viewModel.commentStore,
                preferences: viewModel.preferences
            )
            .environment(\.goatPalette, palette)
        }
        .onChange(of: viewModel.pendingExternalPRURL) { _, url in
            guard let url else { return }
            viewModel.pendingExternalPRURL = nil
            openURL(url)
        }
        .task(id: viewModel.thread) {
            await viewModel.load()
        }
    }

    // MARK: - Main Content

    private var mainPane: some View {
        ZStack(alignment: .bottom) {
            contentBody
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay(alignment: .top) {
                    ThreadGitActionFailureBanner(thread: viewModel.thread, store: viewModel.feedbackStore)
                        .padding(.horizontal, 12)
                        .padding(.top, 8)
                }

            if let title = viewModel.selectionActionTitle {
                ReviewSelectionActionBar(
                    title: title,
                    canOpenComment: viewModel.canOpenRangeComment,
                    onOpenComment: openCommentSheet,
                    onClear: { viewModel.clearCommentSelection() }
                )
            }
        }
    }

    @ViewBuilder
    private var contentBody: some View {
        if viewModel.showConnectionNotice {
            ScrollView {
                GoatErrorStateView(
                    symbolName: "wifi.slash",
                    title: "\(viewModel.environmentLabel) unavailable",
                    message: "Reconnect to load review changes for this thread.",
                    retryTitle: "Retry",
                    onRetry: { Task { await viewModel.refresh() } }
                )
                .padding(.top, 24)
            }
            .refreshable { await viewModel.refresh() }
        } else if viewModel.isLoading && !viewModel.hasLoadedOnce {
            GoatLoadingSkeletonView(label: "Loading diff…", rowCount: 3)
        } else {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    listHeaderBanners
                    primaryDiffBody
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .refreshable { await viewModel.refresh() }
        }
    }

    @ViewBuilder
    private var listHeaderBanners: some View {
        if let error = viewModel.errorMessage {
            VStack(alignment: .leading, spacing: 4) {
                Text("Review unavailable")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(error)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(palette.card.color)
            .overlay(alignment: .bottom) {
                Rectangle()
                    .fill(palette.border.color)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
            }
        }

        if let notice = viewModel.visibleParsedDiff.notice {
            VStack(alignment: .leading, spacing: 4) {
                Text("PARTIAL DIFF")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.warning.color)
                Text(notice)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foreground.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(palette.groupedCard.color)
            .overlay(alignment: .bottom) {
                Rectangle()
                    .fill(palette.border.color)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
            }
        }

        if viewModel.allFilesHidden {
            GoatEmptyStateView(
                symbolName: "line.3.horizontal.decrease.circle",
                title: "Only test files changed",
                subtitle: "Test files are hidden from this review.",
                actionTitle: "Show test files",
                onAction: { viewModel.showAllFiles() }
            )
            .padding(.top, 20)
        }
    }

    @ViewBuilder
    private var primaryDiffBody: some View {
        if viewModel.allFilesHidden {
            EmptyView()
        } else if let selectedSection = viewModel.selectedSection {
            switch viewModel.visibleParsedDiff {
            case .empty:
                stateCard(
                    title: "No changes",
                    detail: selectedSection.subtitle ?? "This diff is empty."
                )

            case .raw(let text, let reason, _):
                VStack(alignment: .leading, spacing: 12) {
                    Text(reason)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    ScrollView(.horizontal, showsIndicators: false) {
                        Text(text)
                            .font(.system(size: max(12, viewModel.codeFontSize), weight: .regular, design: .monospaced))
                            .foregroundStyle(palette.foreground.color)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
                .background(palette.card.color)

            case .files(let files, _, _, _, _):
                ThreadReviewDiffContent(
                    viewModel: viewModel,
                    files: files,
                    onOpenCommentSheet: openCommentSheet
                )
            }
        } else if viewModel.errorMessage == nil {
            stateCard(
                title: "No review diffs",
                detail: "This thread has no ready turn diffs and the worktree diff is empty."
            )
        }
    }

    private func stateCard(title: String, detail: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title)
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            Text(detail)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 20)
        .background(palette.card.color)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    // MARK: - Toolbar

    private var trailingToolbarPlacement: ToolbarItemPlacement {
        #if os(iOS)
        .topBarTrailing
        #else
        .automatic
        #endif
    }

    @ToolbarContentBuilder
    private var toolbarContent: some ToolbarContent {
        if viewModel.showChangedFilesToggle {
            ToolbarItem(placement: trailingToolbarPlacement) {
                Button {
                    viewModel.isChangedFilesPresented.toggle()
                } label: {
                    Image(systemName: "sidebar.right")
                        .foregroundStyle(
                            viewModel.isChangedFilesPresented ? palette.focus.color : palette.icon.color
                        )
                }
                .accessibilityLabel(
                    viewModel.isChangedFilesPresented ? "Hide changed files" : "Show changed files"
                )
            }
        }

        ToolbarItem(placement: trailingToolbarPlacement) {
            gitControlsMenu
        }

        if viewModel.showSectionToolbar {
            ToolbarItem(placement: trailingToolbarPlacement) {
                selectDiffMenu
            }
        }
    }

    private var gitControlsMenu: some View {
        Menu {
            Button(action: {}) {
                Text(viewModel.gitBranchLabel)
                Text(viewModel.gitStatusSummary)
            }
            .disabled(true)

            let quick = viewModel.quickGitAction
            Button {
                Task { await viewModel.runQuickGitAction(navigator: navigator) }
            } label: {
                Text(quick.label)
                if let hint = quick.hint, !hint.isEmpty {
                    Text(hint)
                }
                Image(systemName: quick.sfSymbol)
            }
            .disabled(quick.disabled)

            Button {
                Task { await viewModel.refresh() }
            } label: {
                Text("Review changes")
                Text("Turn diffs and worktree changes")
                Image(systemName: "text.bubble")
            }

            if navigator?.canOpen(.gitOverview) == true {
                Button {
                    navigator?.navigate(.gitOverview(viewModel.thread))
                } label: {
                    Text("More")
                    Text("Commit, files, branches")
                    Image(systemName: "ellipsis")
                }
            }
        } label: {
            Image(systemName: "arrow.triangle.branch")
                .foregroundStyle(palette.icon.color)
        }
        .accessibilityLabel("Git controls")
    }

    private var selectDiffMenu: some View {
        Menu {
            Section {
                sectionMenuButton(viewModel.sectionMenu.branchChanges, title: "Changes")
                sectionMenuButton(viewModel.sectionMenu.workingTree, title: "Uncommitted")
                sectionMenuButton(viewModel.sectionMenu.latestTurn, title: "Latest turn")
            }

            Section {
                Button {
                    viewModel.toggleHideTestFiles()
                } label: {
                    Label(
                        "Hide test files",
                        systemImage: viewModel.hideTestFiles ? "checkmark" : "line.3.horizontal.decrease"
                    )
                }
            }

            if !viewModel.sectionMenu.turns.isEmpty {
                Menu("Turn") {
                    ForEach(viewModel.sectionMenu.turns) { section in
                        Button {
                            viewModel.selectSection(section.id)
                        } label: {
                            Text(section.title)
                            if let subtitle = section.subtitle, !subtitle.isEmpty {
                                Text(subtitle)
                            }
                            if section.id == viewModel.selectedSection?.id {
                                Image(systemName: "checkmark")
                            }
                        }
                    }
                }
            }
        } label: {
            Image(systemName: "ellipsis")
                .foregroundStyle(palette.icon.color)
        }
        .accessibilityLabel("Select diff")
    }

    private func sectionMenuButton(_ section: ThreadReviewSectionPayload?, title: String) -> some View {
        Button {
            if let section { viewModel.selectSection(section.id) }
        } label: {
            if let section, section.id == viewModel.selectedSection?.id {
                Label(title, systemImage: "checkmark")
            } else {
                Text(title)
            }
        }
        .disabled(section == nil)
    }

    private func openCommentSheet() {
        if let navigator, navigator.canOpen(.threadReviewComment) {
            navigator.navigate(.threadReviewComment(viewModel.thread))
        } else {
            isStandaloneCommentSheetPresented = true
        }
    }
}

// MARK: - Selection Action Bar (RN `ReviewSelectionActionBar`)

private struct ReviewSelectionActionBar: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let canOpenComment: Bool
    let onOpenComment: () -> Void
    let onClear: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            if canOpenComment {
                Button(action: onOpenComment) {
                    pillContent(symbol: "text.bubble")
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
            } else {
                pillContent(symbol: "line.3.horizontal.decrease.circle")
            }

            Button(action: onClear) {
                Image(systemName: "xmark")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(palette.primaryForeground.color)
                    .frame(width: 48, height: 48)
                    .background(Circle().fill(palette.primary.color))
                    .contentShape(Circle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel("Clear selection")
        }
        .padding(.horizontal, 18)
        .padding(.bottom, 18)
    }

    private func pillContent(symbol: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: symbol)
                .font(.system(size: 15, weight: .semibold))
            Text(title)
                .font(.system(size: 15, weight: .semibold))
                .lineLimit(1)
        }
        .foregroundStyle(palette.primaryForeground.color)
        .padding(.horizontal, 20)
        .frame(maxWidth: .infinity, minHeight: 48)
        .background(Capsule(style: .continuous).fill(palette.primary.color))
        .contentShape(Capsule(style: .continuous))
    }
}

// MARK: - Navigation Header Modifier

private struct ReviewNavigationHeaderModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let title: String
    let subtitle: String

    @ViewBuilder
    func body(content: Content) -> some View {
        if #available(iOS 26.0, macOS 26.0, *) {
            if subtitle.isEmpty {
                content.navigationTitle(title)
            } else {
                content
                    .navigationTitle(title)
                    .navigationSubtitle(subtitle)
            }
        } else {
            content
                .navigationTitle(title)
                .toolbar {
                    ToolbarItem(placement: .principal) {
                        VStack(spacing: 1) {
                            Text(title)
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            if !subtitle.isEmpty {
                                Text(subtitle)
                                    .font(.system(size: 12, weight: .medium))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                    .lineLimit(1)
                            }
                        }
                    }
                }
        }
    }
}
