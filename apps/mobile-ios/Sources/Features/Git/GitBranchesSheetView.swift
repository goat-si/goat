import SwiftUI

/// Native iOS sheet for RN `GitBranchesSheet.tsx` (matching `GitBranches--default-main-only.png`).
public struct GitBranchesSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    @State private var viewModel: GitBranchesViewModel
    private let loadOnAppear: Bool

    public init(thread: GoatThreadRef, client: any GoatCoreClientProtocol) {
        _viewModel = State(initialValue: GitBranchesViewModel(thread: thread, client: client))
        self.loadOnAppear = true
    }

    init(viewModel: GitBranchesViewModel, loadOnAppear: Bool = false) {
        _viewModel = State(initialValue: viewModel)
        self.loadOnAppear = loadOnAppear
    }

    public var body: some View {
        @Bindable var bindableModel = viewModel

        VStack(spacing: 0) {
            GitSheetHeader(
                title: "Branches & worktrees",
                closeAccessibilityLabel: "Close",
                onClose: closeSheet
            )

            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    ThreadGitActionFailureBanner(thread: viewModel.thread, store: viewModel.feedbackStore)

                    if viewModel.status == nil,
                       viewModel.localBranches.isEmpty,
                       let errorMessage = viewModel.loadErrorMessage {
                        GitSheetLoadErrorCard(
                            title: "Could not load branches",
                            message: errorMessage,
                            isLoading: viewModel.isLoadingBranches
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
        }
        .background(palette.sheet.color.ignoresSafeArea())
        #if os(iOS)
        .toolbar(.hidden, for: .navigationBar)
        #endif
        .task {
            if loadOnAppear {
                await viewModel.load()
            }
        }
    }

    private func newBranchCard(branchName: Binding<String>) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            sectionEyebrow("NEW BRANCH")

            branchTextField(
                placeholder: "feature/mobile-polish",
                text: branchName,
                accessibilityLabel: "New branch name"
            )

            GoatPrimaryButton(
                "Create & checkout",
                systemImage: "plus",
                isFullWidth: true,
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
            sectionEyebrow("NEW WORKTREE")

            branchTextField(
                placeholder: "main",
                text: baseBranch,
                accessibilityLabel: "Worktree base branch"
            )

            branchTextField(
                placeholder: "feature/mobile-thread",
                text: branchName,
                accessibilityLabel: "Worktree branch name"
            )

            GoatPrimaryButton(
                "Create worktree",
                systemImage: "square.split.2x1",
                isFullWidth: true,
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
            sectionEyebrow("EXISTING BRANCHES")

            if viewModel.isLoadingBranches {
                Text("Loading branches...")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 4)
            } else if viewModel.localBranches.isEmpty {
                Text("No local branches found.")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 4)
            } else {
                ForEach(viewModel.localBranches) { branch in
                    branchRow(branch)
                }
            }

            if viewModel.nextCursor != nil {
                GoatSecondaryButton(
                    "Load more",
                    systemImage: "arrow.down.circle",
                    isFullWidth: true,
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
        let borderColor = branch.current
            ? palette.foreground.color.opacity(0.4)
            : palette.border.color
        let borderWidth: CGFloat = branch.current ? 1.5 : GoatTokens.Layout.borderWidth

        return Button {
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
                Text(viewModel.subtitle(for: branch))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .strokeBorder(borderColor, lineWidth: borderWidth)
            )
            .contentShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .opacity(disabled ? 0.45 : 1.0)
        .disabled(disabled)
        .accessibilityAddTraits(branch.current ? .isSelected : [])
    }

    private func sectionEyebrow(_ title: String) -> some View {
        Text(title)
            .font(.system(size: 12, weight: .bold))
            .tracking(1)
            .foregroundStyle(palette.foregroundMuted.color)
    }

    private func branchTextField(
        placeholder: String,
        text: Binding<String>,
        accessibilityLabel: String
    ) -> some View {
        TextField(placeholder, text: text)
            .font(.body)
            .foregroundStyle(palette.foreground.color)
            .autocorrectionDisabled(true)
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.sheet.color)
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
