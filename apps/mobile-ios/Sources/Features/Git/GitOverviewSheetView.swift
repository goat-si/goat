import SwiftUI

/// Native iOS sheet for RN `GitOverviewSheet.tsx` (pass-1 TICKET-20, pass-2 U5-31..U5-34).
public struct GitOverviewSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    @State private var viewModel: GitOverviewViewModel
    private let loadOnAppear: Bool

    public init(thread: GoatThreadRef, client: any GoatCoreClientProtocol) {
        _viewModel = State(initialValue: GitOverviewViewModel(thread: thread, client: client))
        self.loadOnAppear = true
    }

    init(viewModel: GitOverviewViewModel, loadOnAppear: Bool = false) {
        _viewModel = State(initialValue: viewModel)
        self.loadOnAppear = loadOnAppear
    }

    public var body: some View {
        @Bindable var bindableModel = viewModel

        VStack(spacing: 0) {
            GitSheetHeader(
                title: viewModel.currentBranchLabel,
                subtitle: viewModel.statusSummary,
                closeAccessibilityLabel: "Close",
                onClose: closeSheet
            )

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    ThreadGitActionFailureBanner(thread: viewModel.thread, store: viewModel.feedbackStore)

                    if viewModel.status == nil, let errorMessage = viewModel.loadErrorMessage {
                        GitSheetLoadErrorCard(
                            title: "Could not load git status",
                            message: errorMessage,
                            isLoading: viewModel.isLoading
                        ) {
                            Task { await viewModel.load() }
                        }
                    } else {
                        overviewMenuCard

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
        .alert(
            bindableModel.alertTitle ?? "",
            isPresented: $bindableModel.isAlertPresented
        ) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(bindableModel.alertMessage ?? "")
        }
    }

    private var overviewMenuCard: some View {
        VStack(spacing: 0) {
            ForEach(viewModel.menuRows) { row in
                GitOverviewRow(
                    symbol: row.item.icon.sfSymbol,
                    label: row.item.label,
                    description: row.descriptionText,
                    isDisabled: row.item.disabled
                ) {
                    handleMenuRowTap(row)
                }
                rowHairline
            }

            if let pullRow = viewModel.pullLatestRow {
                GitOverviewRow(
                    symbol: "arrow.down.circle",
                    label: "Pull latest",
                    description: pullRow.description,
                    isDisabled: pullRow.disabled
                ) {
                    Task { _ = await viewModel.pullLatest() }
                }
                rowHairline
            }

            GitOverviewRow(
                symbol: "text.bubble",
                label: "Review changes",
                description: "Inspect changes, uncommitted edits, and turn diffs",
                isDisabled: viewModel.isBusy || !viewModel.isRepo
            ) {
                openReviewChanges()
            }

            rowHairline

            GitOverviewRow(
                symbol: "arrow.triangle.branch",
                label: "Branches & worktrees",
                description: viewModel.branchesDescription,
                isDisabled: viewModel.isBusy || !viewModel.isRepo
            ) {
                navigator?.navigate(.gitBranches(viewModel.thread))
            }
        }
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }

    private var rowHairline: some View {
        Rectangle()
            .fill(palette.hairlineColor)
            .frame(height: GoatTokens.Layout.hairlineWidth)
            .padding(.leading, 56)
    }

    private func worktreeSection(path: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("WORKTREE")
                .font(.system(size: 12, weight: .bold))
                .tracking(1)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 4)

            Text(path)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 18, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                )
        }
    }

    private func handleMenuRowTap(_ row: ThreadGitSheetMenuRow) {
        switch viewModel.resolveSelection(for: row) {
        case .none:
            return
        case .navigate(let route):
            navigator?.navigate(route)
        case .dismissAndRunAction(let request):
            let model = viewModel
            closeSheet()
            Task { _ = await model.runAction(request) }
        case .openURL(let url):
            #if os(iOS)
            openURL(url) { accepted in
                if !accepted {
                    Task { @MainActor in
                        viewModel.reportOpenPRFailed()
                    }
                }
            }
            #else
            openURL(url)
            #endif
        case .showAlert(let title, let message):
            viewModel.presentAlert(title: title, message: message)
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

/// Leading circular `xmark` close button + centered title & optional subtitle (matches RN `SheetHeader`).
struct GitSheetHeader: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    var subtitle: String? = nil
    var closeAccessibilityLabel: String = "Close"
    var leadingCancelTitle: String? = nil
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
            .padding(.horizontal, leadingCancelTitle == nil ? 64 : 84)

            HStack {
                if let leadingCancelTitle {
                    Button(action: onClose) {
                        Text(leadingCancelTitle)
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 4)
                            .goatMinTouchTarget()
                    }
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .accessibilityLabel(closeAccessibilityLabel)
                } else {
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
                }
                Spacer()
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 14)
        .padding(.bottom, 10)
    }
}

/// One action row inside the grouped `GitOverviewSheetView` card.
private struct GitOverviewRow: View {
    @Environment(\.goatPalette) private var palette
    let symbol: String
    let label: String
    let description: String?
    let isDisabled: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(alignment: .center, spacing: 14) {
                Image(systemName: symbol)
                    .font(.system(size: 18, weight: .regular))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24, height: 24)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 3) {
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
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 14)
            .frame(minHeight: 56, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .opacity(isDisabled ? 0.45 : 1.0)
        .disabled(isDisabled)
    }
}

/// Fail-closed load error card with explicit retry button shared across Git sheets.
struct GitSheetLoadErrorCard: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let message: String
    let isLoading: Bool
    let onRetry: () -> Void

    var body: some View {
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
            GoatPrimaryButton(
                "Retry",
                systemImage: "arrow.clockwise",
                isFullWidth: true,
                isDisabled: isLoading,
                action: onRetry
            )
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
