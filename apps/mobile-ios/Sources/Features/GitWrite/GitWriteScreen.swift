import SwiftUI

/// GOAT 2 Native M4-B Git Write screen: staging, commit composer, branch/worktree management,
/// and single-use confirmation fencing for destructive discard & stash actions.
public struct GitWriteScreen: View {
    @Environment(\.goatPalette) private var palette
    @State private var viewModel: GitWriteViewModel
    public let onBack: (() -> Void)?

    public init(
        client: any GitWriteClientProtocol,
        onBack: (() -> Void)? = nil
    ) {
        _viewModel = State(initialValue: GitWriteViewModel(client: client))
        self.onBack = onBack
    }

    public var body: some View {
        ZStack {
            VStack(spacing: 0) {
                GitWriteHeaderBar(
                    currentBranch: viewModel.snapshot?.currentBranch ?? "",
                    repoPath: viewModel.snapshot?.repoPath ?? "",
                    isBusy: viewModel.isBusy,
                    onBack: onBack,
                    onOpenPicker: { viewModel.pickerState.isPresented = true },
                    onRefresh: { Task { await viewModel.load() } }
                )

                Divider().overlay(palette.border.color)

                contentBody
            }
            .background(palette.screen.color.ignoresSafeArea())

            if let confirmation = viewModel.activeConfirmation {
                Color.black.opacity(0.45)
                    .ignoresSafeArea()
                    .onTapGesture {
                        if !viewModel.isBusy {
                            viewModel.cancelPendingChallenge()
                        }
                    }

                TimelineView(.periodic(from: .now, by: 1.0)) { _ in
                    GitConfirmationChallengeDialog(
                        confirmation: confirmation,
                        remainingSeconds: viewModel.remainingConfirmationSeconds(),
                        isBusy: viewModel.isBusy,
                        errorMessage: viewModel.feedback?.isError == true ? viewModel.feedback?.message : nil,
                        isArmed: Binding(
                            get: { viewModel.isConfirmationArmed },
                            set: { viewModel.setConfirmationArmed($0) }
                        ),
                        onConfirm: { Task { await viewModel.confirmPendingChallenge(requireArmed: true) } },
                        onCancel: { viewModel.cancelPendingChallenge() }
                    )
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
        .sheet(isPresented: $viewModel.pickerState.isPresented) {
            GitBranchWorktreePickerSheet(viewModel: viewModel)
                .environment(\.goatPalette, palette)
        }
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading repository state", rowCount: 3)

        case .offline(let message):
            GoatErrorStateView(
                symbolName: "wifi.slash",
                title: "Repository offline",
                message: message,
                retryTitle: "Reconnect",
                onRetry: { Task { await viewModel.load() } }
            )

        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load repository",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )

        case .loaded(let snapshot):
            ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    bannersSection

                    if snapshot.files.isEmpty {
                        GoatEmptyStateView(
                            symbolName: "checkmark.circle",
                            title: "Working tree clean",
                            subtitle: "No modified, staged, or untracked files on \(snapshot.currentBranch).",
                            actionTitle: "Refresh",
                            onAction: { Task { await viewModel.load() } }
                        )
                    } else {
                        stagedSection
                        unstagedSection
                    }

                    GitCommitComposerCard(
                        subject: $viewModel.commitDraft.subject,
                        bodyText: $viewModel.commitDraft.body,
                        amend: $viewModel.commitDraft.amend,
                        subjectCharCount: viewModel.commitSubjectCharCount,
                        validationMessage: viewModel.commitValidationMessage,
                        canCommit: viewModel.canCommit,
                        isBusy: viewModel.isBusy,
                        onCommit: { Task { await viewModel.commit() } }
                    )

                    destructiveActionsCard(snapshot: snapshot)
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .scrollDismissesKeyboard(.interactively)
            .refreshable {
                await viewModel.load()
            }
        }
    }

    @ViewBuilder
    private var bannersSection: some View {
        if viewModel.isBusy {
            HStack(spacing: 8) {
                ProgressView().tint(palette.primary.color)
                Text("Applying Git change…")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(.horizontal, 4)
        }

        if case .offline(let message) = viewModel.lastError {
            GitWriteStatusBanner(
                symbolName: "wifi.slash",
                title: "Host offline",
                message: message,
                tone: .warning
            )
        }

        if viewModel.hasMergeConflicts {
            GitWriteStatusBanner(
                symbolName: "exclamationmark.triangle.fill",
                title: "Unresolved merge conflicts",
                message: "Commits, branch checkouts, and stashes are blocked until conflicts are resolved.",
                tone: .danger
            )
        }

        if let feedback = viewModel.feedback {
            let isDuplicateOffline: Bool = {
                if case .offline = viewModel.lastError, feedback.isError { return true }
                return false
            }()
            if !isDuplicateOffline {
                GitWriteStatusBanner(
                    symbolName: feedback.isError ? "xmark.octagon" : "checkmark.circle",
                    title: feedback.isError ? "Action failed" : "Updated",
                    message: feedback.message,
                    tone: feedback.isError ? .danger : .success,
                    onDismiss: { viewModel.dismissFeedback() }
                )
            }
        }
    }

    private var stagedSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Staged changes")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                countBadge(viewModel.stagedFiles.count)
                Spacer()
                if !viewModel.selectedUnstagePaths.isEmpty {
                    GoatSecondaryButton(
                        "Unstage (\(viewModel.selectedUnstagePaths.count))",
                        systemImage: "minus",
                        isDisabled: viewModel.isBusy
                    ) {
                        Task { await viewModel.unstageSelected() }
                    }
                }
            }

            if viewModel.stagedFiles.isEmpty {
                Text("No files staged for commit yet.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 6)
            } else {
                ForEach(viewModel.stagedFiles) { file in
                    GitWorkingFileRow(
                        file: file,
                        isSelected: viewModel.selectedUnstagePaths.contains(file.path),
                        actionTitle: "Unstage",
                        actionSymbol: "minus",
                        isBusy: viewModel.isBusy,
                        onToggleSelection: { viewModel.toggleUnstageSelection(file.path) },
                        onPrimaryAction: { Task { await viewModel.unstageSingleFile(file.path) } }
                    )
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private var unstagedSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Working tree")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                countBadge(viewModel.unstagedFiles.count)
                Spacer()
                if !viewModel.selectedStagePaths.isEmpty {
                    GoatPrimaryButton(
                        "Stage (\(viewModel.selectedStagePaths.count))",
                        systemImage: "plus",
                        isDisabled: viewModel.isBusy
                    ) {
                        Task { await viewModel.stageSelected() }
                    }
                }
            }

            if viewModel.unstagedFiles.isEmpty {
                Text("No unstaged or untracked files.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 6)
            } else {
                ForEach(viewModel.unstagedFiles) { file in
                    GitWorkingFileRow(
                        file: file,
                        isSelected: viewModel.selectedStagePaths.contains(file.path),
                        actionTitle: "Stage",
                        actionSymbol: "plus",
                        isBusy: viewModel.isBusy,
                        onToggleSelection: { viewModel.toggleStageSelection(file.path) },
                        onPrimaryAction: { Task { await viewModel.stageSingleFile(file.path) } }
                    )
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private func destructiveActionsCard(snapshot: GitRepoSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Destructive actions")
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)

            TextField("Stash message (optional)", text: $viewModel.stashMessage)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .padding(12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )

            Toggle("Include untracked files in stash", isOn: $viewModel.stashIncludeUntracked)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .toggleStyle(GitMonochromeToggleStyle())
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)

            HStack(spacing: 10) {
                GoatSecondaryButton(
                    "Discard selected (\(viewModel.selectedStagePaths.count))",
                    systemImage: "trash",
                    isDestructive: true,
                    isFullWidth: true,
                    isDisabled: viewModel.selectedStagePaths.isEmpty || viewModel.isBusy
                ) {
                    let targets = viewModel.selectedStagePaths.sorted()
                    Task { await viewModel.requestDiscardConfirmation(paths: targets) }
                }

                GoatSecondaryButton(
                    "Stash working tree",
                    systemImage: "archivebox",
                    isDestructive: true,
                    isFullWidth: true,
                    isDisabled: snapshot.files.isEmpty || viewModel.hasMergeConflicts || viewModel.isBusy
                ) {
                    Task {
                        await viewModel.requestStashConfirmation(
                            message: viewModel.stashMessage,
                            includeUntracked: viewModel.stashIncludeUntracked
                        )
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    @ViewBuilder
    private func countBadge(_ count: Int) -> some View {
        if count > 0 {
            Text("\(count)")
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
        }
    }
}

#if DEBUG
#Preview("Git Write — Dark") {
    GitWriteScreen(client: PreviewGitWriteClient())
        .environment(\.goatPalette, .dark)
        .preferredColorScheme(.dark)
}

#Preview("Git Write — Light") {
    GitWriteScreen(client: PreviewGitWriteClient())
        .environment(\.goatPalette, .light)
        .preferredColorScheme(.light)
}
#endif
