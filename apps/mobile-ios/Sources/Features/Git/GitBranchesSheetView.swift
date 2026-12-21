import SwiftUI

/// Native iOS sheet for RN `GitBranchesSheet.tsx` (matching `GitBranches--default-main-only.png`).
public struct GitBranchesSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    @State private var viewModel: GitBranchesViewModel
    @State private var pendingDeleteBranch: ThreadGitBranchEntry?
    private let loadOnAppear: Bool

    public init(thread: GoatThreadRef, client: any GoatCoreClientProtocol) {
        _viewModel = State(initialValue: GitBranchesViewModel(thread: thread, client: client))
        self.loadOnAppear = true
    }

    init(viewModel: GitBranchesViewModel, loadOnAppear: Bool = false) {
        _viewModel = State(initialValue: viewModel)
        self.loadOnAppear = loadOnAppear
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        @Bindable var bindableModel = viewModel

        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                ThreadGitActionFailureBanner(thread: viewModel.thread, store: viewModel.feedbackStore)

                if viewModel.status == nil,
                   viewModel.localBranches.isEmpty,
                   let errorMessage = viewModel.loadErrorMessage {
                    GitSheetLoadErrorCard(
                        title: GitL10n.couldNotLoadBranches(locale: effectiveLocale),
                        message: errorMessage,
                        isLoading: viewModel.isLoadingBranches,
                        allowsRetry: viewModel.allowsLoadRetry
                    ) {
                        Task { await viewModel.load() }
                    }
                } else {
                    newBranchCard(branchName: $bindableModel.newBranchName)
                    newWorktreeCard(
                        baseBranch: $bindableModel.worktreeBaseBranch,
                        branchName: $bindableModel.worktreeBranchName
                    )
                    existingBranchesSection
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 8)
            .padding(.bottom, 32)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(palette.sheet.color.ignoresSafeArea())
        .modifier(
            GitNativeSheetHeaderModifier(
                title: GitL10n.branchesAndWorktrees(locale: effectiveLocale),
                closeAccessibilityLabel: GitL10n.close(locale: effectiveLocale),
                onClose: closeSheet
            )
        )
        .alert(
            pendingDeleteBranch.map { GitL10n.deleteBranchConfirmTitle(branch: $0.name, locale: effectiveLocale) } ?? "",
            isPresented: Binding(
                get: { pendingDeleteBranch != nil },
                set: { if !$0 { pendingDeleteBranch = nil } }
            )
        ) {
            Button(GitL10n.cancel(locale: effectiveLocale), role: .cancel) {
                pendingDeleteBranch = nil
            }
            Button(GitL10n.delete(locale: effectiveLocale), role: .destructive) {
                guard let target = pendingDeleteBranch else { return }
                pendingDeleteBranch = nil
                Task { _ = await viewModel.deleteBranch(target) }
            }
        } message: {
            if let target = pendingDeleteBranch {
                Text(GitL10n.deleteBranchConfirmMessage(branch: target.name, locale: effectiveLocale))
            }
        }
        .task {
            if loadOnAppear {
                await viewModel.load()
                await viewModel.observeLiveBranchChanges()
            }
        }
    }

    private func newBranchCard(branchName: Binding<String>) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            sectionEyebrow(GitL10n.newBranchEyebrow(locale: effectiveLocale))

            branchTextField(
                placeholder: "feature/mobile-polish",
                text: branchName,
                accessibilityLabel: GitL10n.newBranchNameLabel(locale: effectiveLocale)
            )

            GitSheetActionButton(
                GitL10n.createAndCheckout(locale: effectiveLocale),
                systemImage: "plus",
                tone: .primary,
                isDisabled: !viewModel.canCreateBranch
            ) {
                Task {
                    let succeeded = await viewModel.createBranch()
                    if succeeded {
                        closeSheet()
                    }
                }
            }
        }
        .padding(16)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func newWorktreeCard(
        baseBranch: Binding<String>,
        branchName: Binding<String>
    ) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            sectionEyebrow(GitL10n.newWorktreeEyebrow(locale: effectiveLocale))

            branchTextField(
                placeholder: "main",
                text: baseBranch,
                accessibilityLabel: GitL10n.worktreeBaseBranchLabel(locale: effectiveLocale)
            )

            branchTextField(
                placeholder: "feature/mobile-thread",
                text: branchName,
                accessibilityLabel: GitL10n.worktreeBranchNameLabel(locale: effectiveLocale)
            )

            GitSheetActionButton(
                GitL10n.createWorktree(locale: effectiveLocale),
                systemImage: "square.split.2x1",
                tone: .primary,
                isDisabled: !viewModel.canSubmitWorktree
            ) {
                Task {
                    let succeeded = await viewModel.createWorktree()
                    if succeeded {
                        closeSheet()
                    }
                }
            }
        }
        .padding(16)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private var existingBranchesSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            sectionEyebrow(GitL10n.existingBranchesEyebrow(locale: effectiveLocale))

            if viewModel.isLoadingBranches {
                Text(GitL10n.loadingBranches(locale: effectiveLocale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 4)
            } else if viewModel.localBranches.isEmpty {
                Text(GitL10n.noLocalBranches(locale: effectiveLocale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 4)
            } else {
                ForEach(viewModel.localBranches) { branch in
                    branchRow(branch)
                }
            }

            if viewModel.nextCursor != nil {
                GitSheetActionButton(
                    GitL10n.loadMore(locale: effectiveLocale),
                    systemImage: "arrow.down.circle",
                    tone: .secondary,
                    isDisabled: viewModel.isFetchingNextPage
                ) {
                    Task { await viewModel.loadMore() }
                }
                .padding(.top, 4)
            }
        }
    }

    private func branchRow(_ branch: ThreadGitBranchEntry) -> some View {
        let disabled = viewModel.isBranchDisabled(branch)
        let showDelete = viewModel.showsDeleteAction(for: branch)
        let canDelete = viewModel.canDeleteBranch(branch)
        let borderColor = branch.current
            ? palette.foreground.color.opacity(0.4)
            : palette.border.color
        let borderWidth: CGFloat = branch.current ? 1.5 : GoatTokens.Layout.borderWidth

        return HStack(spacing: 8) {
            Button {
                Task {
                    let succeeded = await viewModel.checkoutBranch(branch)
                    if succeeded {
                        closeSheet()
                    }
                }
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(branch.name)
                        .font(.body.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text(viewModel.subtitle(for: branch, locale: effectiveLocale))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .disabled(disabled)
            .accessibilityAddTraits(branch.current ? .isSelected : [])

            if showDelete {
                Button(role: .destructive) {
                    pendingDeleteBranch = branch
                } label: {
                    Image(systemName: "trash")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .disabled(!canDelete)
                .opacity(canDelete ? 1.0 : 0.45)
                .accessibilityLabel(GitL10n.deleteBranchNamed(branch.name, locale: effectiveLocale))
            }
        }
        .padding(.leading, 16)
        .padding(.trailing, showDelete ? 6 : 16)
        .padding(.vertical, showDelete ? 6 : 12)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(borderColor, lineWidth: borderWidth)
        )
        .opacity(disabled ? 0.45 : 1.0)
        .contextMenu {
            if canDelete {
                Button(role: .destructive) {
                    pendingDeleteBranch = branch
                } label: {
                    Label(GitL10n.deleteBranch(locale: effectiveLocale), systemImage: "trash")
                }
            }
        }
    }

    private func sectionEyebrow(_ title: String) -> some View {
        Text(title)
            .font(.system(size: 12, weight: .bold))
            .tracking(GoatL10n.tracking(for: 1, locale: effectiveLocale))
            .foregroundStyle(palette.foregroundMuted.color)
    }

    private func branchTextField(
        placeholder: String,
        text: Binding<String>,
        accessibilityLabel: String
    ) -> some View {
        TextField(placeholder, text: text)
            .font(.system(size: 16, weight: .regular))
            .foregroundStyle(palette.foreground.color)
            .autocorrectionDisabled(true)
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .frame(minHeight: 46)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .accessibilityLabel(accessibilityLabel)
    }

    private func closeSheet() {
        if let navigator {
            navigator.goBack()
        } else {
            dismiss()
        }
    }
}
