import SwiftUI

/// Native iOS sheet for RN `GitCommitSheet.tsx` (single commit message editor + checkable file list, U5-33).
public struct GitCommitSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    @State private var viewModel: GitCommitViewModel
    private let loadOnAppear: Bool

    public init(thread: GoatThreadRef, client: any GoatCoreClientProtocol) {
        _viewModel = State(initialValue: GitCommitViewModel(thread: thread, client: client))
        self.loadOnAppear = true
    }

    init(viewModel: GitCommitViewModel, loadOnAppear: Bool = false) {
        _viewModel = State(initialValue: viewModel)
        self.loadOnAppear = loadOnAppear
    }

    public var body: some View {
        @Bindable var bindableModel = viewModel

        VStack(spacing: 0) {
            GitSheetHeader(
                title: "Commit changes",
                subtitle: viewModel.branchSubtitle,
                closeAccessibilityLabel: "Cancel commit",
                leadingCancelTitle: "Cancel",
                onClose: closeSheet
            )

            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    ThreadGitActionFailureBanner(thread: viewModel.thread, store: viewModel.feedbackStore)

                    if viewModel.status == nil, let errorMessage = viewModel.loadErrorMessage {
                        GitSheetLoadErrorCard(
                            title: "Could not load changed files",
                            message: errorMessage,
                            isLoading: viewModel.isLoading
                        ) {
                            Task { await viewModel.load() }
                        }
                    } else {
                        if viewModel.isDefaultRef {
                            Text("You’re on the default branch. You can create a new branch when committing.")
                                .font(.subheadline)
                                .foregroundStyle(palette.warning.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }

                        commitMessageSection(message: $bindableModel.commitMessage)
                        changedFilesSection
                        actionButtonsSection
                    }
                }
                .padding(.horizontal, 20)
                .padding(.top, 12)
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

    private func commitMessageSection(message: Binding<String>) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Commit message")
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)

            TextField(
                "Describe your changes…",
                text: message,
                axis: .vertical
            )
            .font(.body)
            .foregroundStyle(palette.foreground.color)
            .lineLimit(4...8)
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .frame(minHeight: 96, alignment: .topLeading)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
            )
            .accessibilityLabel("Commit message")

            if viewModel.gitTextGenerationAvailable {
                Text("Leave empty to generate a message automatically.")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    private var changedFilesSection: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .center, spacing: 8) {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Changed files")
                        .font(.system(size: 16, weight: .bold))
                        .foregroundStyle(palette.foreground.color)
                    Text(viewModel.selectionSummaryText)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                Spacer(minLength: 8)
                if !viewModel.allFiles.isEmpty {
                    Button(viewModel.allSelected ? "Deselect all" : "Select all") {
                        viewModel.toggleSelectAll()
                    }
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
            }
            .padding(.bottom, 8)

            if viewModel.allFiles.isEmpty {
                Text("No changed files to commit.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 12)
            } else {
                ForEach(viewModel.allFiles) { file in
                    Rectangle()
                        .fill(palette.hairlineColor)
                        .frame(height: GoatTokens.Layout.hairlineWidth)
                    commitFileRow(file)
                }
            }
        }
    }

    private func commitFileRow(_ file: ThreadGitWorkingTreeFile) -> some View {
        let included = viewModel.isFileIncluded(file.path)
        let components = splitPath(file.path)

        return Button {
            viewModel.toggleFile(file.path)
        } label: {
            HStack(alignment: .center, spacing: 12) {
                ZStack {
                    if included {
                        Circle()
                            .fill(palette.primary.color)
                            .frame(width: 22, height: 22)
                        Image(systemName: "checkmark")
                            .font(.system(size: 12, weight: .bold))
                            .foregroundStyle(palette.primaryForeground.color)
                    } else {
                        Circle()
                            .strokeBorder(palette.border.color, lineWidth: 1.5)
                            .frame(width: 22, height: 22)
                    }
                }
                .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 2) {
                    Text(components.name)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if let directory = components.directory {
                        Text(directory)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                HStack(spacing: 6) {
                    Text("+\(ThreadGitActionsLogic.formatDiffCount(file.insertions))")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.diffAddForeground.color)
                    Text("−\(ThreadGitActionsLogic.formatDiffCount(file.deletions))")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.diffRemoveForeground.color)
                }
                .goatTabularDigits()
            }
            .padding(.vertical, 12)
            .frame(minHeight: 56, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .accessibilityLabel(file.path)
        .accessibilityValue(included ? "Selected" : "Not selected")
    }

    private var actionButtonsSection: some View {
        VStack(spacing: 10) {
            GoatPrimaryButton(
                "Commit changes",
                systemImage: "checkmark",
                isFullWidth: true,
                isDisabled: !viewModel.canCommit
            ) {
                Task {
                    let succeeded = await viewModel.submitCommit(featureBranch: false)
                    if succeeded {
                        closeSheet()
                    }
                }
            }

            GoatSecondaryButton(
                "Commit on a new branch",
                systemImage: "arrow.branch",
                isFullWidth: true,
                isDisabled: !viewModel.canCommitOnNewBranch
            ) {
                Task {
                    let succeeded = await viewModel.submitCommit(featureBranch: true)
                    if succeeded {
                        closeSheet()
                    }
                }
            }
        }
    }

    private func splitPath(_ path: String) -> (name: String, directory: String?) {
        guard let slash = path.lastIndex(of: "/") else {
            return (path, nil)
        }
        let name = String(path[path.index(after: slash)...])
        let directory = String(path[..<slash])
        return (name.isEmpty ? path : name, directory.isEmpty ? nil : directory)
    }

    private func closeSheet() {
        if let navigator {
            navigator.goBack()
        } else {
            dismiss()
        }
    }
}
