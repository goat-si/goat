import SwiftUI

/// Native iOS sheet for RN `GitCommitSheet.tsx` (single commit message editor + checkable file list, U5-33).
public struct GitCommitSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    @State private var viewModel: GitCommitViewModel
    @State private var asksToDiscard = false
    private let loadOnAppear: Bool

    public init(thread: GoatThreadRef, client: any GoatCoreClientProtocol) {
        _viewModel = State(initialValue: GitCommitViewModel(thread: thread, client: client))
        self.loadOnAppear = true
    }

    init(viewModel: GitCommitViewModel, loadOnAppear: Bool = false) {
        _viewModel = State(initialValue: viewModel)
        self.loadOnAppear = loadOnAppear
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        @Bindable var bindableModel = viewModel

        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                ThreadGitActionFailureBanner(thread: viewModel.thread, store: viewModel.feedbackStore)

                if viewModel.status == nil, let errorMessage = viewModel.loadErrorMessage {
                    GitSheetLoadErrorCard(
                        title: GitL10n.couldNotLoadChangedFiles(locale: effectiveLocale),
                        message: errorMessage,
                        isLoading: viewModel.isLoading,
                        allowsRetry: viewModel.allowsLoadRetry
                    ) {
                        Task { await viewModel.load() }
                    }
                } else {
                    if viewModel.isDefaultRef {
                        Text(GitL10n.defaultBranchCommitWarning(locale: effectiveLocale))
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
        .background(palette.sheet.color.ignoresSafeArea())
        .modifier(
            GitNativeSheetHeaderModifier(
                title: GitL10n.commitChanges(locale: effectiveLocale),
                subtitle: viewModel.localizedBranchSubtitle(locale: effectiveLocale),
                closeAccessibilityLabel: GitL10n.cancelCommit(locale: effectiveLocale),
                onClose: { if viewModel.trimmedMessage.isEmpty { closeSheet() } else { asksToDiscard = true } }
            )
        )
        .goatKeepsUnsavedText(!viewModel.trimmedMessage.isEmpty, asksToDiscard: $asksToDiscard, onDiscard: closeSheet)
        .task {
            if loadOnAppear {
                await viewModel.load()
            }
        }
    }

    private func commitMessageSection(message: Binding<String>) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(GitL10n.commitMessage(locale: effectiveLocale))
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.foreground.color)

            TextField(
                GitL10n.describeChangesPlaceholder(locale: effectiveLocale),
                text: message,
                axis: .vertical
            )
            .font(.system(size: 16, weight: .regular))
            .foregroundStyle(palette.foreground.color)
            .lineLimit(4...8)
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .frame(minHeight: 96, alignment: .topLeading)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .accessibilityLabel(GitL10n.commitMessage(locale: effectiveLocale))

            if viewModel.gitTextGenerationAvailable {
                Text(GitL10n.autoGenerateMessageHint(locale: effectiveLocale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    private var changedFilesSection: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .center, spacing: 8) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(GitL10n.changedFiles(locale: effectiveLocale))
                        .font(.system(size: 17, weight: .bold))
                        .foregroundStyle(palette.foreground.color)
                    Text(viewModel.localizedSelectionSummaryText(locale: effectiveLocale))
                        .font(.system(size: 13, weight: .regular))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                Spacer(minLength: 8)
                if !viewModel.allFiles.isEmpty {
                    Button(viewModel.allSelected
                        ? GitL10n.deselectAll(locale: effectiveLocale)
                        : GitL10n.selectAll(locale: effectiveLocale)) {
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
                Text(GitL10n.noChangedFiles(locale: effectiveLocale))
                    .font(.system(size: 14, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 16)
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
        .accessibilityValue(included
            ? GitL10n.selected(locale: effectiveLocale)
            : GitL10n.notSelected(locale: effectiveLocale))
    }

    private var actionButtonsSection: some View {
        VStack(spacing: 8) {
            GitSheetActionButton(
                GitL10n.commitChanges(locale: effectiveLocale),
                systemImage: "checkmark",
                tone: .primary,
                isDisabled: !viewModel.canCommit
            ) {
                Task {
                    let succeeded = await viewModel.submitCommit(featureBranch: false)
                    if succeeded {
                        closeSheet()
                    }
                }
            }

            GitSheetActionButton(
                GitL10n.commitOnNewBranch(locale: effectiveLocale),
                systemImage: "arrow.branch",
                tone: .text,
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

    /// A commit can finish after the sheet was closed. Going back then would close the page below.
    private func closeSheet() {
        if let navigator {
            guard navigator.shows(.gitCommit(viewModel.thread)) else { return }
            navigator.goBack()
        } else {
            dismiss()
        }
    }
}
