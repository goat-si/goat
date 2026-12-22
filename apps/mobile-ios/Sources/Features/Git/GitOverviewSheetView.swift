import SwiftUI

/// Native iOS sheet for RN `GitOverviewSheet.tsx` (pass-1 TICKET-20, pass-2 U5-31..U5-34).
public struct GitOverviewSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    @State private var viewModel: GitOverviewViewModel
    @State private var isLinkPromptPresented = false
    @State private var linkReferenceInput = ""
    @State private var worktreeInventory: WorktreeInventoryViewModel?
    private let loadOnAppear: Bool
    private let gitInitClient: (any GoatGitInitPatchClientProtocol)?
    private let makeWorktreeInventory: (@MainActor () -> WorktreeInventoryViewModel?)?

    /// `makeWorktreeInventory` builds the Worktrees sheet's model; without it the row is not shown.
    public init(
        thread: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        makeWorktreeInventory: (@MainActor () -> WorktreeInventoryViewModel?)? = nil
    ) {
        _viewModel = State(initialValue: GitOverviewViewModel(thread: thread, client: client))
        self.loadOnAppear = true
        self.gitInitClient = client as? any GoatGitInitPatchClientProtocol
        self.makeWorktreeInventory = makeWorktreeInventory
    }

    init(viewModel: GitOverviewViewModel, loadOnAppear: Bool = false) {
        _viewModel = State(initialValue: viewModel)
        self.loadOnAppear = loadOnAppear
        self.gitInitClient = nil
        self.makeWorktreeInventory = nil
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        @Bindable var bindableModel = viewModel

        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                ThreadGitActionFailureBanner(thread: viewModel.thread, store: viewModel.feedbackStore)

                if let connectionError = viewModel.connectionErrorMessage, !connectionError.isEmpty {
                    HStack(alignment: .center, spacing: 10) {
                        Image(systemName: "wifi.exclamationmark")
                            .font(.subheadline)
                            .foregroundStyle(palette.warning.color)
                            .accessibilityHidden(true)
                        Text(connectionError)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        Button {
                            viewModel.dismissConnectionError()
                        } label: {
                            Image(systemName: "xmark")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.icon.color)
                                .frame(
                                    width: GoatTokens.Layout.minTouchTarget,
                                    height: GoatTokens.Layout.minTouchTarget
                                )
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .padding(.trailing, -12)
                        .padding(.vertical, -10)
                        .accessibilityLabel(GitL10n.dismissConnectionError(locale: effectiveLocale))
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 12)
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 16, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                    )
                }

                if viewModel.status == nil, let errorMessage = viewModel.loadErrorMessage {
                    GitSheetLoadErrorCard(
                        title: GitL10n.couldNotLoadGitStatus(locale: effectiveLocale),
                        message: errorMessage,
                        isLoading: viewModel.isLoading,
                        allowsRetry: viewModel.allowsLoadRetry
                    ) {
                        Task { await viewModel.load() }
                    }
                } else {
                    if let gitInitClient, let status = viewModel.status, !status.isRepo {
                        GitInitBanner(
                            thread: viewModel.thread,
                            client: gitInitClient,
                            folder: viewModel.worktreePath,
                            canWrite: viewModel.canWriteSourceControl,
                            locale: effectiveLocale,
                            onInitialized: { await viewModel.refresh() }
                        )
                    } else {
                        overviewMenuCard
                    }

                    if makeWorktreeInventory != nil {
                        worktreesCard
                    }

                    if !viewModel.linkedPullRequests.isEmpty {
                        GitOverviewLinkedPullRequestsSection(
                            terminology: viewModel.terminology,
                            links: viewModel.linkedPullRequests,
                            canEdit: viewModel.canLinkPullRequests,
                            canWatch: viewModel.canWatchPullRequests,
                            onOpen: { link in
                                openLinkedPullRequest(link)
                            },
                            onToggleWatch: { link in
                                Task { _ = await viewModel.toggleWatch(link) }
                            },
                            onUnlink: { link in
                                Task { _ = await viewModel.unlinkPullRequest(link) }
                            }
                        )
                    }

                    if let worktreePath = viewModel.worktreePath {
                        worktreeSection(path: worktreePath)
                    }
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 8)
            .padding(.bottom, 28)
        }
        .refreshable {
            await viewModel.refresh()
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .modifier(
            GitNativeSheetHeaderModifier(
                title: viewModel.localizedCurrentBranchLabel(locale: effectiveLocale),
                subtitle: viewModel.localizedStatusSummary(locale: effectiveLocale),
                closeAccessibilityLabel: GitL10n.close(locale: effectiveLocale),
                onClose: closeSheet
            )
        )
        .task {
            if loadOnAppear {
                await viewModel.load()
                await viewModel.observeLiveStatusChanges()
            }
        }
        .sheet(item: $worktreeInventory) { model in
            WorktreeInventorySheetView(viewModel: model)
                .environment(\.goatPalette, palette)
        }
        .alert(
            bindableModel.alertTitle ?? "",
            isPresented: $bindableModel.isAlertPresented
        ) {
            Button(GitL10n.ok(locale: effectiveLocale), role: .cancel) {}
        } message: {
            Text(bindableModel.alertMessage ?? "")
        }
        .alert(
            GitL10n.linkChangeRequest(singular: viewModel.terminology.singular, locale: effectiveLocale),
            isPresented: $isLinkPromptPresented
        ) {
            TextField(
                GitL10n.linkFieldPlaceholder(singular: viewModel.terminology.singular, locale: effectiveLocale),
                text: $linkReferenceInput
            )
            Button(GitL10n.cancel(locale: effectiveLocale), role: .cancel) {
                linkReferenceInput = ""
            }
            Button(GitL10n.linkAction(locale: effectiveLocale)) {
                let reference = linkReferenceInput
                linkReferenceInput = ""
                Task { _ = await viewModel.linkPullRequest(reference: reference) }
            }
        } message: {
            Text(GitL10n.linkPromptMessage(singular: viewModel.terminology.singular, locale: effectiveLocale))
        }
    }

    private var canOpenPullRequest: Bool {
        ThreadGitPullRequestRouting.canOpen(route: viewModel.openPullRequestRoute, navigator: navigator)
    }

    private var overviewMenuCard: some View {
        VStack(spacing: 0) {
            ForEach(viewModel.visibleMenuRows(canOpenPullRequest: canOpenPullRequest, locale: effectiveLocale)) { row in
                GitOverviewRow(
                    symbol: row.item.icon.sfSymbol,
                    label: row.item.label,
                    description: row.descriptionText,
                    isDisabled: row.item.disabled
                ) {
                    handleMenuRowTap(row)
                }
            }

            if let pullRow = viewModel.localizedPullLatestRow(locale: effectiveLocale) {
                GitOverviewRow(
                    symbol: "arrow.down.circle",
                    label: GitL10n.pullLatest(locale: effectiveLocale),
                    description: pullRow.description,
                    isDisabled: pullRow.disabled
                ) {
                    Task { _ = await viewModel.pullLatest() }
                }
            }

            GitOverviewRow(
                symbol: "text.bubble",
                label: GitL10n.reviewChanges(locale: effectiveLocale),
                description: GitL10n.reviewChangesDescription(locale: effectiveLocale),
                isDisabled: viewModel.isBusy || !viewModel.isRepo
            ) {
                openReviewChanges()
            }

            GitOverviewRow(
                symbol: "point.topleft.down.curvedto.point.bottomright.up",
                label: GitL10n.branchesAndWorktrees(locale: effectiveLocale),
                description: viewModel.localizedBranchesDescription(locale: effectiveLocale),
                isDisabled: viewModel.isBusy || !viewModel.isRepo
            ) {
                navigator?.navigate(.gitBranches(viewModel.thread))
            }

            if viewModel.canLinkPullRequests {
                GitOverviewRow(
                    symbol: "link",
                    label: GitL10n.linkChangeRequest(singular: viewModel.terminology.singular, locale: effectiveLocale),
                    description: GitL10n.linkChangeRequestDescription(singular: viewModel.terminology.singular, locale: effectiveLocale),
                    isDisabled: viewModel.isBusy
                ) {
                    linkReferenceInput = ""
                    isLinkPromptPresented = true
                }
            }
        }
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
    }

    private var worktreesCard: some View {
        GitOverviewRow(
            symbol: "square.stack.3d.up",
            label: WorktreeInventoryL10n.openRow(locale: effectiveLocale),
            description: WorktreeInventoryL10n.openRowDescription(locale: effectiveLocale),
            isDisabled: false
        ) {
            worktreeInventory = makeWorktreeInventory?()
        }
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
    }

    private func worktreeSection(path: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(GitL10n.worktree(locale: effectiveLocale))
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 8)

            Text(path)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
        }
    }

    private func handleMenuRowTap(_ row: ThreadGitSheetMenuRow) {
        switch viewModel.resolveSelection(for: row, canOpenPullRequest: canOpenPullRequest) {
        case .none:
            return
        case .navigate(let route):
            navigator?.navigate(route)
        case .replaceAndNavigate(let route):
            guard let navigator,
                  ThreadGitPullRequestRouting.canOpen(route: route, navigator: navigator) else { return }
            navigator.dismissPresentation()
            navigator.navigate(route)
        case .openExternalURL(let url):
            openExternalPullRequestURL(url)
        case .dismissAndRunAction(let request):
            let model = viewModel
            closeSheet()
            Task { _ = await model.runAction(request) }
        case .showAlert(let title, let message):
            viewModel.presentAlert(title: title, message: message)
        }
    }

    private func openLinkedPullRequest(_ link: ThreadGitLinkedPullRequest) {
        let canOpenInApp = ThreadGitPullRequestRouting.canOpen(
            route: viewModel.resolveLinkedPullRequestRoute(link),
            navigator: navigator
        )
        switch viewModel.resolveLinkedPullRequestDestination(link, canOpenInApp: canOpenInApp) {
        case .inApp(let route):
            guard let navigator else { return }
            navigator.dismissPresentation()
            navigator.navigate(route)
        case .externalBrowser(let url):
            openExternalPullRequestURL(url)
        case nil:
            viewModel.reportOpenPRFailed()
        }
    }

    private func openExternalPullRequestURL(_ url: URL) {
        openURL(url) { accepted in
            if !accepted {
                viewModel.reportOpenPRFailed()
            }
        }
    }

    private func openReviewChanges() {
        guard navigator?.canOpen(.threadReview) != false else { return }
        navigator?.dismissPresentation()
        navigator?.navigate(.threadReview(viewModel.thread))
    }

    private func closeSheet() {
        if let navigator {
            navigator.goBack()
        } else {
            dismiss()
        }
    }
}

// MARK: - Shared Git Sheet Chrome

/// Native Liquid Glass navigation header for `GitOverview`, `GitCommit`, and `GitBranches`
/// (RN `SHEET_GLASS_HEADER_OPTIONS` / `SheetHeader.tsx:31-57`, P7T2a-09).
struct GitNativeSheetHeaderModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let title: String
    var subtitle: String? = nil
    var closeAccessibilityLabel: String = "Close"
    let onClose: () -> Void

    @ViewBuilder
    func body(content: Content) -> some View {
        let base = content
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .navigationBarBackButtonHidden(true)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(action: onClose) {
                        Image(systemName: "xmark")
                            .foregroundStyle(palette.icon.color)
                    }
                    .accessibilityLabel(closeAccessibilityLabel)
                }
            }

        if #available(iOS 26.0, macOS 26.0, *) {
            if let subtitle, !subtitle.isEmpty {
                base
                    .navigationTitle(title)
                    .navigationSubtitle(subtitle)
            } else {
                base.navigationTitle(title)
            }
        } else {
            base
                .navigationTitle(title)
                .toolbar {
                    ToolbarItem(placement: .principal) {
                        VStack(spacing: 1) {
                            Text(title)
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            if let subtitle, !subtitle.isEmpty {
                                Text(subtitle)
                                    .font(.system(size: 12, weight: .regular))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                        }
                    }
                }
        }
    }
}

/// Inline circular `xmark` close button + centered title for headerless `GitConfirmSheetView`.
struct GitSheetHeader: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    var subtitle: String? = nil
    var closeAccessibilityLabel: String = "Close"
    let onClose: () -> Void

    var body: some View {
        ZStack {
            VStack(spacing: 2) {
                Text(title)
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(.system(size: 13, weight: .regular))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }
            .padding(.horizontal, 64)

            HStack {
                Button(action: onClose) {
                    ZStack {
                        Circle()
                            .fill(palette.card.color)
                            .frame(width: 40, height: 40)
                            .overlay(
                                Circle()
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                            )
                        Image(systemName: "xmark")
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(palette.foreground.color)
                    }
                    .goatMinTouchTarget()
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel(closeAccessibilityLabel)
                Spacer()
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 14)
        .padding(.bottom, 10)
    }
}

/// One action row inside the grouped `GitOverviewSheetView` card (RN `ListRow` + `ListRowLayout`).
private struct GitOverviewRow: View {
    @Environment(\.goatPalette) private var palette
    let symbol: String
    let label: String
    let description: String?
    let isDisabled: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(alignment: .center, spacing: 12) {
                Image(systemName: symbol)
                    .font(.system(size: 20, weight: .regular))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24, height: 24)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 4) {
                    Text(label)
                        .font(.system(size: 16, weight: .regular))
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if let description, !description.isEmpty {
                        Text(description)
                            .font(.system(size: 14, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }

                Image(systemName: "chevron.right")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color.opacity(0.55))
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 13)
            .frame(minHeight: description == nil ? 56 : 70, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .opacity(isDisabled ? 0.45 : 1.0)
        .disabled(isDisabled)
    }
}

/// Full-width RN-parity capsule button for Git sheets (`Button.tsx` + `SheetActionButton`):
/// borderless soft tonal fill when disabled (matching `GitBranches` & `GitCommit` RN screenshots),
/// solid neutral primary, tonal secondary, or borderless text when enabled.
struct GitSheetActionButton: View {
    enum Tone {
        case primary
        case secondary
        case text
    }

    @Environment(\.goatPalette) private var palette
    @Environment(\.isEnabled) private var environmentIsEnabled
    let title: String
    let systemImage: String
    let tone: Tone
    let isDisabled: Bool
    let action: () -> Void

    init(
        _ title: String,
        systemImage: String,
        tone: Tone = .primary,
        isDisabled: Bool = false,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.systemImage = systemImage
        self.tone = tone
        self.isDisabled = isDisabled
        self.action = action
    }

    private var isEffectivelyDisabled: Bool {
        isDisabled || !environmentIsEnabled
    }

    private var backgroundColor: Color {
        if isEffectivelyDisabled {
            return palette.groupedCard.color.opacity(0.55)
        }
        switch tone {
        case .primary:
            return palette.primary.color
        case .secondary:
            return palette.groupedCard.color
        case .text:
            return .clear
        }
    }

    private var foregroundColor: Color {
        if isEffectivelyDisabled {
            return palette.foregroundMuted.color
        }
        switch tone {
        case .primary:
            return palette.primaryForeground.color
        case .secondary, .text:
            return palette.foreground.color
        }
    }

    private var labelWeight: Font.Weight {
        switch tone {
        case .primary: return .semibold
        case .secondary, .text: return .medium
        }
    }

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: systemImage)
                    .font(.system(size: 16, weight: .medium))
                Text(title)
                    .font(.system(size: 15, weight: labelWeight))
                    .lineLimit(1)
                    .minimumScaleFactor(GoatChromeMetrics.pillMinimumScaleFactor)
                    .allowsTightening(true)
            }
            .foregroundStyle(foregroundColor)
            .padding(.horizontal, 24)
            .frame(maxWidth: .infinity, minHeight: 48)
            .background(
                Capsule(style: .continuous)
                    .fill(backgroundColor)
            )
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isDisabled)
    }
}

/// Fail-closed load error card shared across Git sheets; omits Retry when the core bridge is unattached (P7T2a-08).
struct GitSheetLoadErrorCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let title: String
    let message: String
    let isLoading: Bool
    var allowsRetry: Bool = true
    let onRetry: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "exclamationmark.triangle")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.warning.color)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
            }
            Text(message)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            if allowsRetry {
                GoatPrimaryButton(
                    GitL10n.retry(locale: effectiveLocale),
                    systemImage: "arrow.clockwise",
                    isFullWidth: true,
                    isDisabled: isLoading,
                    action: onRetry
                )
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}
