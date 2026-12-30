import SwiftUI

/// Guards the Changed files auxiliary pane on wide viewports (>= 820pt, matching `WorkspaceInspectorLayout`)
/// so iPad Mini Portrait (744pt) never crushes the diff pane beside a 280pt sidebar + 280pt file list.
public enum ThreadReviewAuxiliaryPolicy {
    public static func supportsAuxiliaryPane(
        isSplitView: Bool,
        horizontalRegular: Bool,
        viewportWidth: CGFloat
    ) -> Bool {
        isSplitView && horizontalRegular && viewportWidth >= WorkspaceInspectorLayout.minViewportWidth
    }
}

/// Native iOS port of RN `ReviewSheet` (`apps/mobile/src/features/review/ReviewSheet.tsx`).
/// Pushed screen (no Done button, U5-01) with section menu, hide-test-files filter, split-view
/// Changed files auxiliary pane, Git controls menu, pull-to-refresh, and tap/long-press selection.
public struct ThreadReviewScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.threadHeaderLayout) private var threadHeaderLayout
    @Environment(\.openURL) private var openURL
    @Environment(\.locale) private var locale
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    @State private var viewModel: ThreadReviewViewModel
    @State private var isStandaloneCommentSheetPresented = false
    @State private var windowMetrics: ThreadWindowMetrics?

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

    private var isSplitView: Bool {
        threadHeaderLayout?.usesSplitView ?? (navigator?.usesColumns == true)
    }

    /// Matches RN `lib/layout.ts:330,380-381` and `WorkspaceInspectorLayout.minViewportWidth` (820pt):
    /// auxiliary Changed files pane only exists in wide split-view layouts so iPad Mini Portrait (744pt)
    /// never crushes the diff column to < 200pt.
    private var supportsAuxiliaryPane: Bool {
        let viewportWidth = windowMetrics?.width ?? ThreadWindowMetrics.launchUsableWidth
        return ThreadReviewAuxiliaryPolicy.supportsAuxiliaryPane(
            isSplitView: isSplitView,
            horizontalRegular: horizontalSizeClass == .regular,
            viewportWidth: viewportWidth
        )
    }

    public var body: some View {
        @Bindable var bindableModel = viewModel

        HStack(spacing: 0) {
            mainPane

            if viewModel.isChangedFilesPresented,
               viewModel.showsChangedFilesToggle(supportsAuxiliaryPane: supportsAuxiliaryPane) {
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
        .navigationBarBackButtonHidden(isSplitView)
        #if os(iOS)
        .background { ThreadWindowMetricsReader(metrics: $windowMetrics) }
        #endif
        .toolbar {
            toolbarContent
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
        .task(id: viewModel.thread) {
            await viewModel.load()
        }
        .onReceive(
            NotificationCenter.default.publisher(for: ComposerDraftStore.draftDidChangeNotification).receive(on: DispatchQueue.main)
        ) { note in
            viewModel.draftChanged(key: note.userInfo?[ComposerDraftStore.draftKeyUserInfoKey] as? String)
        }
        .alert(
            bindableModel.alertTitle ?? "",
            isPresented: $bindableModel.isAlertPresented
        ) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) {}
        } message: {
            Text(bindableModel.alertMessage ?? "")
        }
    }

    // MARK: - Main Content

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var mainPane: some View {
        ZStack(alignment: .bottom) {
            contentBody
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay(alignment: .top) {
                    ThreadGitActionFailureBanner(thread: viewModel.thread, store: viewModel.feedbackStore)
                        .padding(.horizontal, 12)
                        .padding(.top, 8)
                }

            VStack(spacing: 0) {
                if let notice = viewModel.hunkActions.notice {
                    ReviewHunkNoticeBar(
                        notice: notice,
                        isBusy: viewModel.hunkActions.isBusy,
                        locale: effectiveLocale,
                        onUndo: { Task { await viewModel.undoHunkAction() } },
                        onDismiss: { viewModel.hunkActions.dismissNotice() }
                    )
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
        .modifier(ReviewRevertHunkAlert(viewModel: viewModel, locale: effectiveLocale))
    }

    @ViewBuilder
    private var contentBody: some View {
        if viewModel.showConnectionNotice {
            ScrollView {
                GoatErrorStateView(
                    symbolName: "wifi.slash",
                    title: GoatL10n.sourceText("\(viewModel.environmentLabel) unavailable"),
                    message: GoatL10n.sourceText("Reconnect to load review changes for this thread."),
                    retryTitle: GoatL10n.sourceText("Retry"),
                    onRetry: { Task { await viewModel.refresh() } }
                )
                .padding(.top, 24)
            }
            .refreshable { await viewModel.refresh() }
        } else if viewModel.isLoading && !viewModel.hasLoadedOnce {
            GoatLoadingSkeletonView(label: GoatL10n.sourceText("Loading diff…"), rowCount: 3)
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
                Text(GoatL10n.sourceText("Review unavailable"))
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
                Text(GoatL10n.sourceText("PARTIAL DIFF"))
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
            VStack(spacing: 8) {
                Text(GoatL10n.sourceText("Only test files changed"))
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .multilineTextAlignment(.center)
                Text(GoatL10n.sourceText("Test files are hidden from this review."))
                    .font(.system(size: 15, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                GoatPrimaryButton(GoatL10n.sourceText("Show test files")) {
                    viewModel.showAllFiles()
                }
                .padding(.top, 12)
            }
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 32)
            .padding(.vertical, 32)
        }
    }

    @ViewBuilder
    private var primaryDiffBody: some View {
        if viewModel.allFilesHidden {
            EmptyView()
        } else if let selectedSection = viewModel.selectedSection {
            switch viewModel.visibleParsedDiff {
            case .empty where viewModel.isSelectedSectionLoading:
                GoatLoadingSkeletonView(label: ThreadReviewSectionL10n.loadingDiff(locale: effectiveLocale), rowCount: 3)

            case .empty where viewModel.selectedSectionProblem != nil:
                stateCard(
                    title: ThreadReviewSectionL10n.unavailableTitle(locale: effectiveLocale),
                    detail: viewModel.selectedSectionProblem ?? ""
                )

            case .empty:
                stateCard(
                    title: GoatL10n.sourceText("No changes"),
                    detail: selectedSection.subtitle ?? GoatL10n.sourceText("This diff is empty.")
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
                title: GoatL10n.sourceText("No review diffs"),
                detail: GoatL10n.sourceText("This thread has no ready turn diffs and the worktree diff is empty.")
            )
        }
    }

    private func stateCard(title: String, detail: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .font(.system(size: 15, weight: .bold))
                .foregroundStyle(palette.foreground.color)
            Text(detail)
                .font(.system(size: 14, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 18)
        .background(palette.card.color)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    // MARK: - Toolbar

    private var leadingToolbarPlacement: ToolbarItemPlacement {
        #if os(iOS)
        .topBarLeading
        #else
        .navigation
        #endif
    }

    private var trailingToolbarPlacement: ToolbarItemPlacement {
        #if os(iOS)
        .topBarTrailing
        #else
        .automatic
        #endif
    }

    @ToolbarContentBuilder
    private var toolbarContent: some ToolbarContent {
        if isSplitView {
            ToolbarItem(placement: leadingToolbarPlacement) {
                Button {
                    viewModel.returnToThread(navigator: navigator)
                } label: {
                    Image(systemName: "chevron.left")
                        .foregroundStyle(palette.icon.color)
                }
                .accessibilityLabel(GoatL10n.sourceText("Back to chat"))
            }
        }

        if viewModel.showSectionToolbar || showsGitControlsMenu {
            ToolbarItemGroup(placement: trailingToolbarPlacement) {
                if viewModel.showSectionToolbar {
                    selectDiffMenu
                }

                if showsGitControlsMenu {
                    gitControlsMenu
                }
            }
        }

        if viewModel.showsChangedFilesToggle(supportsAuxiliaryPane: supportsAuxiliaryPane) {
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
                    viewModel.isChangedFilesPresented ? GoatL10n.sourceText("Hide changed files") : GoatL10n.sourceText("Show changed files")
                )
            }
        }
    }

    private var showsGitControlsMenu: Bool {
        let canOpenPR = ThreadGitPullRequestRouting.canOpen(
            route: viewModel.openPullRequestRoute,
            navigator: navigator
        )
        let canOpenConfirm = navigator?.canOpen(.gitConfirm) == true
        return viewModel.showsGitControlsMenu(
            canOpenPullRequest: canOpenPR,
            canOpenGitConfirm: canOpenConfirm,
            canOpenGitOverview: navigator?.canOpen(.gitOverview) == true
        )
    }

    private var gitControlsMenu: some View {
        Menu {
            Section(GoatL10n.sourceText("Git controls")) {
                Button(action: {}) {
                    Text(viewModel.gitBranchLabel)
                    Text(viewModel.gitStatusSummary)
                    Image(systemName: "point.topleft.down.curvedto.point.bottomright.up")
                }
                .disabled(true)

                let quick = viewModel.quickGitAction
                let canOpenPR = ThreadGitPullRequestRouting.canOpen(
                    route: viewModel.openPullRequestRoute,
                    navigator: navigator
                )
                let canOpenConfirm = navigator?.canOpen(.gitConfirm) == true
                if viewModel.showsQuickGitAction(
                    canOpenPullRequest: canOpenPR,
                    canOpenGitConfirm: canOpenConfirm
                ) {
                    Button {
                        Task {
                            await viewModel.runQuickGitAction(
                                navigator: navigator,
                                openExternalURL: { openExternalPullRequestURL($0) }
                            )
                        }
                    } label: {
                        Text(quick.label)
                        if let hint = quick.hint, !hint.isEmpty {
                            Text(hint)
                        }
                        Image(systemName: quick.sfSymbol)
                    }
                    .disabled(quick.disabled)
                }

                Button {
                    Task { await viewModel.refresh() }
                } label: {
                    Text(GoatL10n.sourceText("Review changes"))
                    Text(GoatL10n.sourceText("Turn diffs and worktree changes"))
                    Image(systemName: "text.bubble")
                }
                .disabled(!viewModel.isGitRepo)

                if viewModel.mergeBackAvailable && viewModel.canMergeBack {
                    Button {
                        Task { await viewModel.runMergeBack() }
                    } label: {
                        Text(GoatL10n.sourceText("Merge back to source"))
                        Text(GoatL10n.sourceText("Bring this thread's latest turn into its source"))
                        Image(systemName: "arrow.triangle.merge")
                    }
                }

                if navigator?.canOpen(.gitOverview) == true {
                    Button {
                        navigator?.navigate(.gitOverview(viewModel.thread))
                    } label: {
                        Text(GoatL10n.sourceText("More"))
                        Text(GoatL10n.sourceText("Commit, files, branches"))
                        Image(systemName: "ellipsis")
                    }
                }
            }
        } label: {
            Image(systemName: "point.topleft.down.curvedto.point.bottomright.up")
                .foregroundStyle(palette.icon.color)
        }
        .accessibilityLabel(GoatL10n.sourceText("Git controls"))
    }

    private func openExternalPullRequestURL(_ url: URL) {
        openURL(url) { accepted in
            if !accepted {
                viewModel.reportOpenPRFailed()
            }
        }
    }

    private var selectDiffMenu: some View {
        Menu {
            Section(GoatL10n.sourceText("Select diff")) {
                branchMenuButton
                sectionMenuButton(viewModel.sectionMenu.workingTree, title: GoatL10n.sourceText("Uncommitted"))
                stagedMenuButton
                sectionMenuButton(viewModel.sectionMenu.latestTurn, title: GoatL10n.sourceText("Latest turn"))
            }

            Section {
                Toggle(
                    isOn: Binding(
                        get: { viewModel.hideTestFiles },
                        set: { _ in viewModel.toggleHideTestFiles() }
                    )
                ) {
                    Label(GoatL10n.sourceText("Hide test files"), systemImage: "line.3.horizontal.decrease")
                }
            }

            if !viewModel.sectionMenu.turns.isEmpty {
                Menu(GoatL10n.sourceText("Turn")) {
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

            commitMenu
        } label: {
            Image(systemName: "ellipsis")
                .foregroundStyle(palette.icon.color)
        }
        .accessibilityLabel(GoatL10n.sourceText("Select diff"))
    }

    @ViewBuilder private var commitMenu: some View {
        let title = FilesL10n.text("Commit", ko: "커밋", effectiveLocale)
        if !viewModel.commits.isEmpty {
            Menu(title) {
                ForEach(viewModel.commits) { commit in
                    Toggle(isOn: Binding(
                        get: { viewModel.selectedSection?.commitSHA == commit.sha },
                        set: { _ in viewModel.selectCommit(commit) }
                    )) {
                        Text(commit.reviewTitle)
                        Text(commit.reviewSubtitle)
                    }
                }
            }
        } else if viewModel.commitsErrorMessage != nil {
            Button(action: {}) {
                Text(title)
                Text(FilesL10n.text("Couldn't read the commits", ko: "커밋을 읽지 못했어요", effectiveLocale))
            }
            .disabled(true)
        }
    }

    private func sectionMenuButton(_ section: ThreadReviewSectionPayload?, title: String) -> some View {
        sectionToggle(section) { Text(title) }
    }

    private var branchMenuButton: some View {
        sectionToggle(viewModel.sectionMenu.branchChanges) {
            Text(ThreadReviewSectionL10n.changes(locale: effectiveLocale))
            if viewModel.branchErrorMessage != nil {
                Text(ThreadReviewSectionL10n.branchUnavailable(locale: effectiveLocale))
            }
        }
    }

    private var stagedMenuButton: some View {
        sectionToggle(viewModel.stagedSection) {
            Text(ThreadReviewHunkL10n.stagedTitle(locale: effectiveLocale))
            if viewModel.stagedErrorMessage != nil {
                Text(ThreadReviewHunkL10n.stagedUnavailable(locale: effectiveLocale))
            }
        }
    }

    private func sectionToggle<Label: View>(
        _ section: ThreadReviewSectionPayload?, @ViewBuilder label: () -> Label
    ) -> some View {
        Toggle(
            isOn: Binding(
                get: { section != nil && section?.id == viewModel.selectedSection?.id },
                set: { _ in
                    if let section { viewModel.selectSection(section.id) }
                }
            ),
            label: label
        )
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

struct ReviewSelectionActionBar: View {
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
            .accessibilityLabel(GoatL10n.sourceText("Clear selection"))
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
