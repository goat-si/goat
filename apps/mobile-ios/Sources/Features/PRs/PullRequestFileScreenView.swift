import SwiftUI

private struct SnapshotPRInlineReviewService: PRInlineReviewService {
    let context: PRInlineReviewContext; let delegate: GoatCorePRInlineReviewService
    func loadReviewContext(prID: String) async throws -> PRInlineReviewContext { context }
    func submitReview(prID: String, submission: PRReviewSubmission) async throws { try await delegate.submitReview(prID: prID, submission: submission) }
    func replyToThread(prID: String, threadID: String, body: String) async throws -> ReviewThreadComment { try await delegate.replyToThread(prID: prID, threadID: threadID, body: body) }
    func setThreadResolved(prID: String, threadID: String, resolved: Bool) async throws -> ReviewThread { try await delegate.setThreadResolved(prID: prID, threadID: threadID, resolved: resolved) }
}

/// Pushed PR diff screen (`.pullRequestFile`) mounting Wave 12E's `PRInlineReviewViewModel` + `PRInlineReviewDiffContent`
/// with word wrap, test-file filter, stale-diff guard, viewed checkboxes, file collapse, paging, and withheld diffs.
public struct PullRequestFileScreenView: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let params: GoatPullRequestFileParams
    public let coordinator: PullRequestCoordinatorStore

    @State private var detail: PullRequestDetailRecord?; @State private var allFiles: [DiffFileDetail] = []
    @State private var withheldFiles: [PullRequestWithheldFileInfo] = []; @State private var loadingWithheldPaths: Set<String> = []
    @State private var threads: [ReviewThread] = []; @State private var linkedThreads: [PullRequestLinkedThread] = []
    @State private var loadedDiffHeadSha: String = ""
    @State private var nextCursor: String?; @State private var truncationNotice: String?
    @State private var collapsedPaths: Set<String> = []; @State private var viewedPaths: Set<String> = []
    @State private var commitViewedPaths: Set<String> = []; @State private var diffViewModel: PRInlineReviewViewModel?
    @State private var isLoading = false; @State private var isLoadingMore = false
    @State private var loadError: String?; @State private var moreError: String?; @State private var viewedError: String?
    @State private var replacingDraftId: String?
    @State private var activeTargetPath: String
    @State private var targetNotFoundPath: String?
    @State private var pendingScrollAnchor: String?
    @State private var scrollNonce = 0
    @State private var seeker = PullRequestDiffTargetSeeker()

    public init(params: GoatPullRequestFileParams, coordinator: PullRequestCoordinatorStore) {
        self.params = params
        self.coordinator = coordinator
        _replacingDraftId = State(initialValue: params.replacingDraftId)
        _activeTargetPath = State(initialValue: params.path)
    }

    private var title: String { params.commit == nil ? locale.sourceText("Changes") : locale.sourceText("Commit changes") }
    private var hideTestFiles: Bool { coordinator.preferences.hideTestFiles }
    private var wordWrap: Bool { coordinator.preferences.codeWordBreak }
    private var permissions: PRReviewPermissions {
        detail?.capabilities.reviewPermissions ?? PRReviewPermissions(verdicts: [], canInlineComment: false, canReply: false, canResolve: false)
    }
    private var isStaleDiff: Bool {
        guard params.commit == nil, !loadedDiffHeadSha.isEmpty, let latest = detail?.entry.headSha, !latest.isEmpty else { return false }
        return loadedDiffHeadSha != latest
    }
    private var canCommentOnDiff: Bool {
        permissions.canInlineComment && params.commit == nil && !isStaleDiff && !isLoading && loadError == nil && !loadedDiffHeadSha.isEmpty
    }
    private var canToggleViewed: Bool {
        params.commit != nil || (detail?.capabilities.canToggleFilesViewed ?? false)
    }
    private var activeViewedPaths: Set<String> { params.commit != nil ? commitViewedPaths : viewedPaths }
    private var activeReplacingDraftID: String? {
        replacingDraftId ?? coordinator.draft(for: params.target).replacingDraftID
    }
    private var lineCommentLabel: String {
        PRReviewRules.lineCommentLabel(isReplacingDraft: activeReplacingDraftID != nil)
    }

    private var visibleFiles: [DiffFileDetail] {
        guard hideTestFiles else { return allFiles }
        let pinnedPath = activeTargetPath.isEmpty ? nil : activeTargetPath
        return allFiles.filter { file in
            file.summary.path == pinnedPath || !PullRequestFilterRules.isTestOrMockFile(file.summary.path)
        }
    }

    private var hiddenTestCount: Int { max(0, allFiles.count - visibleFiles.count) }

    private var headerSubtitle: String {
        let countLabel = visibleFiles.count == 1 ? locale.sourceText("1 file") : locale.sourceText("\(visibleFiles.count) files")
        let prefix = params.commit.map { String($0.prefix(7)) } ?? "#\(params.target.number)"
        let base = "\(prefix) \u{00B7} \(countLabel)"
        guard hideTestFiles, hiddenTestCount > 0 else { return base }
        let hidden = hiddenTestCount == 1 ? locale.sourceText("1 test hidden") : locale.sourceText("\(hiddenTestCount) tests hidden")
        return "\(base) \u{00B7} \(hidden)"
    }

    private var pendingDraftCount: Int { coordinator.draft(for: params.target).comments.count }
    private var refreshNonce: Int { coordinator.refreshNonce(for: params.target) }
    private var fileJumpToken: String? { coordinator.fileJumpByKey[params.target.storageKey]?.token }
    private var canWrite: Bool {
        (detail?.isConnected ?? false) && (detail?.capabilities.canWrite ?? false) && (detail?.entry.canWrite ?? false)
    }
    private var canDrawDraftThread: Bool { PullRequestThreadNavigationHelper.canDrawDraft(navigator: navigator) }
    private var drawableLinkedThreads: [PullRequestLinkedThread] {
        PullRequestThreadNavigationHelper.drawableLinkedThreads(from: linkedThreads, target: params.target, navigator: navigator)
    }

    public var body: some View {
        VStack(spacing: 0) {
            banners
            diffBody
        }
        .background(palette.screen.color.ignoresSafeArea())
        .safeAreaInset(edge: .bottom) { floatingToolbar }
        .navigationTitle(title)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .modifier(PRNavigationSubtitle(text: headerSubtitle))
        .toolbar {
            ToolbarItem(placement: .primaryAction) { overflowMenu }
        }
        .task { await loadInitial(resetHead: true) }
        .onChange(of: refreshNonce) { _, _ in Task { await refreshDetailOnly() } }
        .onChange(of: coordinator.preferences.hideTestFiles) { _, _ in Task { await syncViewModel() } }
        .onChange(of: coordinator.draft(for: params.target)) { _, nextDraft in
            if let rep = replacingDraftId, !nextDraft.comments.contains(where: { $0.id == rep && $0.headSHA != loadedDiffHeadSha }) {
                replacingDraftId = nil
            }
            Task { await syncViewModel() }
        }
        .onChange(of: fileJumpToken) { _, newToken in
            guard let newToken, let jump = coordinator.fileJumpByKey[params.target.storageKey], jump.token == newToken else { return }
            coordinator.consumeFileJump(for: params.target, token: newToken)
            activeTargetPath = jump.path
            Task { await jumpToTarget(path: jump.path, focus: nil) }
        }
    }

    @ViewBuilder
    private var banners: some View {
        if activeReplacingDraftID != nil {
            Text(PRReviewRules.replacingDraftBanner)
                .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.vertical, 8)
                .background(palette.groupedCard.color)
        }
        if let viewedError, !viewedError.isEmpty {
            Text(viewedError)
                .font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.vertical, 6)
        }
        if let targetNotFoundPath, !targetNotFoundPath.isEmpty {
            Text(locale.sourceText("\(targetNotFoundPath) was not found in this diff."))
                .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.vertical, 6)
                .background(palette.groupedCard.color)
        }
        if isStaleDiff {
            HStack(spacing: 10) {
                Text(locale.sourceText("The branch changed. Reload before adding line comments."))
                    .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
                GoatSecondaryButton(locale.sourceText("Reload changes")) { Task { await reloadAfterStale() } }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.vertical, 8)
            .background(palette.groupedCard.color)
        }
    }

    @ViewBuilder
    private var diffBody: some View {
        if detail?.capabilities.diff == false {
            Text(GoatL10n.sourceText("Changed files aren’t available on this host."))
                .font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, maxHeight: .infinity).padding()
        } else if isLoading && allFiles.isEmpty {
            ProgressView().tint(palette.primary.color).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if let loadError, allFiles.isEmpty {
            ScrollView {
                VStack(spacing: 12) {
                    Text(PRReviewRules.loadErrorTitle(changeRequestSingular: permissions.changeRequestSingular))
                        .font(GoatTokens.Typography.headerTitle).foregroundStyle(palette.foreground.color)
                    Text(loadError)
                        .font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                    GoatSecondaryButton(locale.sourceText("Try again")) { Task { await loadInitial(resetHead: true) } }
                }
                .padding(24).frame(maxWidth: .infinity)
            }
        } else if visibleFiles.isEmpty && hiddenTestCount > 0 {
            VStack(spacing: 12) {
                Text(locale.sourceText("Only test files changed")).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                Text(locale.sourceText("Test files are hidden from this review.")).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                GoatPrimaryButton(locale.sourceText("Show test files")) { coordinator.preferences.setHideTestFiles(false) }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity).padding(24)
        } else if visibleFiles.isEmpty && withheldFiles.isEmpty && nextCursor == nil && moreError == nil {
            Text(locale.sourceText("No text changes available."))
                .font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        if let diffViewModel {
                            PRInlineReviewDiffContent(
                                viewModel: diffViewModel, wordWrap: wordWrap, collapsedPaths: collapsedPaths,
                                viewedPaths: activeViewedPaths, canToggleViewed: canToggleViewed,
                                onToggleCollapse: { toggleCollapse($0) },
                                onToggleViewed: { path in Task { await toggleViewed(path) } },
                                onTapLineOverride: { path, lineIndex in handleTapLine(path: path, lineIndex: lineIndex) },
                                onOpenAnnotationOverride: { handleOpenAnnotation($0) }
                            )
                        }
                        withheldSection
                        pagingFooter
                    }
                    .padding(.bottom, 16)
                }
                .refreshable { await loadInitial(resetHead: true) }
                .task(id: scrollNonce) {
                    guard let anchor = pendingScrollAnchor else { return }
                    await Task.yield()
                    withAnimation { proxy.scrollTo(anchor, anchor: .top) }
                    pendingScrollAnchor = nil
                }
            }
        }
    }

    @ViewBuilder
    private var withheldSection: some View {
        let visibleWithheld = withheldFiles.filter { info in
            !allFiles.contains(where: { $0.summary.path == info.path })
                && (!hideTestFiles || !PullRequestFilterRules.isTestOrMockFile(info.path))
        }
        if !visibleWithheld.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(visibleWithheld, id: \.path) { item in
                    let isBusy = loadingWithheldPaths.contains(item.path)
                    Button {
                        guard !isBusy, !isStaleDiff else { return }
                        Task { await loadWithheld(item) }
                    } label: {
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(item.path).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color)
                                    .lineLimit(1).truncationMode(.middle)
                                Text(isBusy ? locale.sourceText("Loading diff…") : locale.sourceText("Diff too large to display. Tap to load it."))
                                    .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            PullRequestDiffStatsView(additions: item.additions, deletions: item.deletions, compact: true)
                        }
                        .padding(GoatTokens.Layout.cardPadding).goatCardStyle(palette)
                    }
                    .buttonStyle(.plain).disabled(isBusy || isStaleDiff)
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        }
    }

    @ViewBuilder
    private var pagingFooter: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let moreError, !moreError.isEmpty {
                Text(moreError).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color)
            }
            if nextCursor != nil {
                GoatSecondaryButton(
                    isLoadingMore ? locale.sourceText("Loading more files…") : (moreError != nil ? locale.sourceText("Retry loading remaining files") : locale.sourceText("Load more files")),
                    isFullWidth: true, isDisabled: isLoadingMore
                ) { Task { await loadMoreFiles() } }
            }
            if let truncationNotice, !truncationNotice.isEmpty {
                Text(truncationNotice).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
    }

    private var overflowMenu: some View {
        Menu {
            if !permissions.verdicts.isEmpty {
                Button { navigator?.navigate(.pullRequestReview(GoatPullRequestReviewParams(target: params.target, mode: .review))) } label: {
                    Label(locale.sourceText("Submit review"), systemImage: "text.bubble")
                }
            }
            if detail?.capabilities.comment == true {
                Button { navigator?.navigate(.pullRequestReview(GoatPullRequestReviewParams(target: params.target, mode: .comment))) } label: {
                    Label(locale.sourceText("Add comment"), systemImage: "plus.bubble")
                }
            }
            Button { coordinator.preferences.toggleCodeWordBreak() } label: {
                Label(locale.sourceText("Word wrap"), systemImage: wordWrap ? "checkmark" : "text.alignleft")
            }
            Button { coordinator.preferences.setHideTestFiles(!hideTestFiles) } label: {
                Label(locale.sourceText("Hide test files"), systemImage: hideTestFiles ? "checkmark" : "line.3.horizontal.decrease")
            }
            if let selected = diffViewModel?.selectedLine {
                if canCommentOnDiff {
                    Button { handleTapLine(path: selected.path, lineIndex: selected.lineIndex) } label: {
                        Label(lineCommentLabel, systemImage: "bubble.left")
                    }
                }
                Button {
                    if let text = diffViewModel?.copySelectedLine() { PullRequestClipboardHelper.copy(text) }
                } label: {
                    Label(locale.sourceText("Copy line"), systemImage: "doc.on.doc")
                }
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .semibold))
                .foregroundStyle(palette.icon.color).goatMinTouchTarget()
        }
        .accessibilityLabel(locale.sourceText("Diff options"))
    }

    private var floatingToolbar: some View {
        // Prompted AI helpers require a draft-capable destination (or composer-draft injection once #6567 lands)
        // so task prompts are never silently discarded on existing threads.
        return HStack(spacing: 10) {
            if canDrawDraftThread { aiHelpersMenu }
            primaryToolbarAction
            GoatIconButton(systemImage: "doc.text.magnifyingglass", accessibilityLabel: locale.sourceText("Changed files")) {
                navigator?.navigate(.pullRequestFiles(GoatPullRequestDiffParams(target: params.target, commit: params.commit)))
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .reviewFloatingGlass(cornerRadius: GoatTokens.Radius.floatingDock)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 8)
    }

    private var aiHelpersMenu: some View {
        let entry = detail?.entry
        let isConnected = detail?.isConnected ?? false
        let isOpen = entry?.state == .open || entry?.state == .draft
        let mergeability = entry?.mergeability
        let shortLabel = entry?.shortLabel ?? "PR"
        let singular = entry?.changeRequestSingular ?? "pull request"
        let canWatch = (detail?.capabilities.canWatch ?? true) && canWrite
        return Menu {
            fileAIHelperItem(title: locale.sourceText("Explain this \(shortLabel)"), systemImage: "book", prompt: "Explain this \(singular). Read the diff and walk through its purpose, the changes, the risks, and what I should read closely before approving. Do not change any code.", isDisabled: !isConnected)
            fileAIHelperItem(title: locale.sourceText("Address feedback"), systemImage: "wrench.and.screwdriver", prompt: "Address the actionable feedback and failing checks on this \(singular).", isDisabled: !isConnected || !isOpen)
            fileAIHelperItem(title: locale.sourceText("Resolve conflicts"), systemImage: "arrow.triangle.branch", prompt: "Resolve this \(singular)'s conflicts with its base branch.", isDisabled: !isConnected || !isOpen || mergeability != .conflicting)
            fileAIHelperItem(title: locale.sourceText("Watch \(shortLabel)"), systemImage: "eye", prompt: "Watch this \(singular) for check results, new feedback, and conflicts.", isDisabled: !isConnected || !isOpen || !canWatch)
        } label: {
            Image(systemName: "wrench")
                .font(.system(size: 16, weight: .medium)).foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color).clipShape(Circle())
                .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        }
        .accessibilityLabel(locale.sourceText("AI helpers"))
    }

    private func fileAIHelperItem(title: String, systemImage: String, prompt: String, isDisabled: Bool) -> some View {
        Button { openAgentDraft(prompt: prompt) } label: { Label(title, systemImage: systemImage) }
            .disabled(isDisabled || !canDrawDraftThread)
    }

    @ViewBuilder
    private var primaryToolbarAction: some View {
        let threads = drawableLinkedThreads
        let workPrompt = "Work on \(detail?.entry.changeRequestSingular ?? "pull request") #\(params.target.number) in \(params.target.repository)"
        if pendingDraftCount > 0 && !permissions.verdicts.isEmpty {
            GoatPrimaryButton(locale.sourceText("Submit review · \(pendingDraftCount)"), isFullWidth: true) {
                navigator?.navigate(.pullRequestReview(GoatPullRequestReviewParams(target: params.target, mode: .review)))
            }
        } else if PullRequestThreadNavigationHelper.shouldChooseThread(threads: threads) {
            Menu {
                PullRequestAgentThreadMenuContent(
                    threads: threads, allowArchived: true, canStartNew: canDrawDraftThread,
                    onStartNew: { openAgentDraft(prompt: workPrompt) }, onSelectThread: { openExistingThread($0) }
                )
            } label: {
                Text(locale.sourceText("Continue thread"))
                    .font(GoatTokens.Typography.pill).lineLimit(1)
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 16)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(Capsule(style: .continuous).fill(palette.primary.color))
            }
            .accessibilityLabel(locale.sourceText("Continue thread"))
        } else if let first = PullRequestThreadNavigationHelper.singleDefaultThread(from: threads) {
            GoatPrimaryButton(locale.sourceText("Continue thread"), isFullWidth: true) { openExistingThread(first) }
        } else if canDrawDraftThread {
            let shortLabel = detail?.entry.shortLabel ?? "PR"
            GoatPrimaryButton(locale.sourceText("Work on \(shortLabel)"), isFullWidth: true) { openAgentDraft(prompt: workPrompt) }
        } else {
            Spacer(minLength: 0)
        }
    }

    // MARK: - Actions & Loading

    private func loadInitial(resetHead: Bool) async {
        isLoading = true; loadError = nil; moreError = nil
        defer { isLoading = false }
        do {
            async let detailTask = coordinator.client.loadPullRequestDetailV2(target: params.target)
            async let diffTask = coordinator.client.loadPullRequestDiff(target: params.target, commit: params.commit, cursor: nil)
            async let activityTask = coordinator.client.loadPullRequestActivity(target: params.target)
            async let linkedTask = coordinator.client.loadPullRequestLinkedThreads(target: params.target)
            let loadedDetail = try await detailTask
            let page = try await diffTask
            let activity = (try? await activityTask) ?? PullRequestActivityRecord()
            linkedThreads = (try? await linkedTask) ?? []
            detail = loadedDetail
            seeker.reset(with: page)
            syncFromSeeker()
            threads = activity.discussions.map(\.thread)
            if resetHead || loadedDiffHeadSha.isEmpty {
                loadedDiffHeadSha = page.headSha.isEmpty ? loadedDetail.entry.headSha : page.headSha
            }
            if params.commit == nil && loadedDetail.capabilities.canToggleFilesViewed {
                viewedPaths = (try? await coordinator.client.loadPullRequestFilesViewed(target: params.target)) ?? []
            }
            let initialPath = activeTargetPath
            let resolved = initialPath.isEmpty ? nil : await seeker.seekTarget(path: initialPath, focus: params.focus) { cursor in
                try await coordinator.client.loadPullRequestDiff(target: params.target, commit: params.commit, cursor: cursor)
            }
            syncFromSeeker()
            await syncViewModel()
            if let resolved { applyResolvedTarget(resolved) }
        } catch {
            loadError = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: GoatL10n.sourceText("Could not load diff."))
        }
    }

    private func jumpToTarget(path: String, focus: GoatPullRequestDiffFocus?) async {
        guard !path.isEmpty else { return }
        let resolved = await seeker.seekTarget(path: path, focus: focus) { cursor in
            try await coordinator.client.loadPullRequestDiff(target: params.target, commit: params.commit, cursor: cursor)
        }
        syncFromSeeker()
        await syncViewModel()
        if let resolved { applyResolvedTarget(resolved) }
    }

    private func applyResolvedTarget(_ resolved: PullRequestDiffTargetSeeker.ResolvedTarget) {
        collapsedPaths.remove(resolved.path)
        diffViewModel?.selectFile(resolved.path)
        if let lineIndex = resolved.lineIndex {
            diffViewModel?.tapLine(path: resolved.path, lineIndex: lineIndex)
        }
        pendingScrollAnchor = resolved.anchorID
        scrollNonce &+= 1
    }

    private func syncFromSeeker() {
        allFiles = seeker.files
        withheldFiles = seeker.withheldFiles
        nextCursor = seeker.nextCursor
        truncationNotice = seeker.truncationNotice
        isLoadingMore = seeker.isLoadingMore
        moreError = seeker.moreError
        targetNotFoundPath = seeker.targetNotFoundPath
    }

    private func refreshDetailOnly() async {
        if let latest = try? await coordinator.client.loadPullRequestDetailV2(target: params.target) { detail = latest }
        if let latestLinked = try? await coordinator.client.loadPullRequestLinkedThreads(target: params.target) { linkedThreads = latestLinked }
        if let activity = try? await coordinator.client.loadPullRequestActivity(target: params.target) {
            threads = activity.discussions.map(\.thread)
            await syncViewModel()
        }
    }

    private func reloadAfterStale() async {
        collapsedPaths = []
        replacingDraftId = nil
        coordinator.updateDraft(for: params.target) { $0.replacingDraftID = nil }
        await loadInitial(resetHead: true)
    }

    private func loadMoreFiles() async {
        isLoadingMore = true
        let resolved = await seeker.loadMoreAndResumePending { cursor in
            try await coordinator.client.loadPullRequestDiff(target: params.target, commit: params.commit, cursor: cursor)
        }
        syncFromSeeker()
        await syncViewModel()
        if let resolved { applyResolvedTarget(resolved) }
    }

    private func loadWithheld(_ item: PullRequestWithheldFileInfo) async {
        loadingWithheldPaths.insert(item.path)
        defer { loadingWithheldPaths.remove(item.path) }
        do {
            let loaded = try await coordinator.client.loadPullRequestWithheldDiff(target: params.target, path: item.path, revision: item.revision)
            let before = seeker.lastResolvedTarget
            seeker.replaceWithheldFile(loaded)
            syncFromSeeker()
            await syncViewModel()
            if let resolved = seeker.lastResolvedTarget, resolved != before { applyResolvedTarget(resolved) }
        } catch {
            moreError = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: GoatL10n.sourceText("Could not load \(item.path)."))
        }
    }

    private func toggleCollapse(_ path: String) {
        if collapsedPaths.remove(path) == nil { collapsedPaths.insert(path) }
    }

    private func toggleViewed(_ path: String) async {
        guard canToggleViewed else { return }
        viewedError = nil
        let wasViewed = activeViewedPaths.contains(path)
        let nextViewed = !wasViewed
        if nextViewed { collapsedPaths.insert(path) } else { collapsedPaths.remove(path) }
        if params.commit != nil {
            if nextViewed { commitViewedPaths.insert(path) } else { commitViewedPaths.remove(path) }
            return
        }
        if nextViewed { viewedPaths.insert(path) } else { viewedPaths.remove(path) }
        do {
            viewedPaths = try await coordinator.client.setPullRequestFilesViewed(target: params.target, updates: [path: nextViewed])
        } catch {
            if wasViewed { viewedPaths.insert(path) } else { viewedPaths.remove(path) }
            viewedError = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: GoatL10n.sourceText("Could not update viewed status."))
        }
    }

    private func syncViewModel() async {
        let ctx = PRInlineReviewContext(
            prID: params.target.storageKey,
            number: params.target.number,
            repository: params.target.repository,
            title: detail?.entry.title ?? "#\(params.target.number)",
            headSHA: loadedDiffHeadSha,
            files: visibleFiles,
            threads: (isStaleDiff || params.commit != nil) ? [] : threads,
            permissions: permissions
        )
        let delegate = GoatCorePRInlineReviewService(client: coordinator.client, target: params.target, commit: params.commit)
        let draft = params.commit == nil ? coordinator.draft(for: params.target).pendingReviewDraft : PendingReviewDraft()
        let vm = PRInlineReviewViewModel(prID: params.target.storageKey, service: SnapshotPRInlineReviewService(context: ctx, delegate: delegate), draft: draft)
        await vm.load()
        if !activeTargetPath.isEmpty { vm.selectFile(activeTargetPath) }
        diffViewModel = vm
    }

    private func handleTapLine(path: String, lineIndex: Int) {
        guard let vm = diffViewModel else { return }
        vm.longPressLine(path: path, lineIndex: lineIndex)
        guard canCommentOnDiff else { return }
        let fileLines = vm.lines(for: path)
        guard fileLines.indices.contains(lineIndex) else { return }
        let row = fileLines[lineIndex]
        guard let position = ReviewPosition.from(line: row) else { return }
        let oldPath = visibleFiles.first(where: { $0.summary.path == path })?.summary.oldPath
        navigateInlineComment(draftId: activeReplacingDraftID, path: path, oldPath: oldPath, position: position, headSha: loadedDiffHeadSha, code: row.content)
    }

    private func handleOpenAnnotation(_ annotation: ReviewInlineAnnotation) {
        switch annotation {
        case .discussion(let thread):
            navigator?.navigate(.pullRequestDiscussion(GoatPullRequestDiscussionParams(target: params.target, discussionId: thread.id)))
        case .draft(let pending):
            navigateInlineComment(draftId: pending.id, path: pending.path, oldPath: pending.oldPath, position: pending.position, headSha: pending.headSHA, code: pending.code)
        }
    }

    private func navigateInlineComment(draftId: String?, path: String, oldPath: String?, position: ReviewPosition, headSha: String, code: String) {
        let (kind, oldLine, newLine): (String, Int?, Int?) = switch position {
        case .added(let n): ("added", nil, n)
        case .deleted(let o): ("deleted", o, nil)
        case .context(let o, let n, _): ("context", o, n)
        }
        navigator?.navigate(.pullRequestInlineComment(GoatPullRequestInlineCommentParams(
            target: params.target, draftId: draftId, path: path, oldPath: oldPath,
            side: position.side.rawValue, oldLine: oldLine, newLine: newLine, positionKind: kind, headSha: headSha, code: code
        )))
    }

    private func openExistingThread(_ thread: PullRequestLinkedThread) {
        PullRequestThreadNavigationHelper.openLinkedThread(thread, target: params.target, navigator: navigator)
    }

    private func openAgentDraft(prompt: String) {
        PullRequestThreadNavigationHelper.launchDraftThread(prompt: prompt, target: params.target, navigator: navigator)
    }
}

struct PRNavigationSubtitle: ViewModifier {
    let text: String
    @Environment(\.goatPalette) private var palette
    @ViewBuilder
    func body(content: Content) -> some View {
        if #available(iOS 26.0, macOS 26.0, *) {
            content.navigationSubtitle(text)
        } else {
            content.safeAreaInset(edge: .top, spacing: 0) {
                Text(text).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits().frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding).padding(.vertical, 4)
                    .background(palette.screen.color)
            }
        }
    }
}
