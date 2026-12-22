import SwiftUI

/// Native iOS sheet for RN `GitConfirmSheet.tsx` (default-branch push / PR confirmation).
public struct GitConfirmSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    @State private var viewModel: GitConfirmViewModel
    private let loadOnAppear: Bool

    public init(
        thread: GoatThreadRef,
        confirmAction: GoatGitConfirmAction?,
        client: any GoatCoreClientProtocol
    ) {
        _viewModel = State(
            initialValue: GitConfirmViewModel(
                thread: thread,
                confirmAction: confirmAction,
                client: client
            )
        )
        self.loadOnAppear = true
    }

    init(viewModel: GitConfirmViewModel, loadOnAppear: Bool = false) {
        _viewModel = State(initialValue: viewModel)
        self.loadOnAppear = loadOnAppear
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var localizedCopy: ThreadGitDefaultBranchConfirmCopy? {
        guard let confirmAction = viewModel.confirmAction,
              let branchName = viewModel.status?.refName,
              !branchName.isEmpty else {
            return nil
        }
        return ThreadGitActionsLogic.resolveDefaultBranchActionDialogCopy(
            action: confirmAction,
            branchName: branchName,
            terminology: viewModel.terminology,
            locale: effectiveLocale
        )
    }

    public var body: some View {
        VStack(spacing: 0) {
            GitSheetHeader(
                title: GitL10n.confirmAction(locale: effectiveLocale),
                closeAccessibilityLabel: GitL10n.closeConfirmation(locale: effectiveLocale),
                onClose: closeSheet
            )

            ScrollView {
                VStack(spacing: 16) {
                    ThreadGitActionFailureBanner(thread: viewModel.thread, store: viewModel.feedbackStore)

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
                        copyBlock
                        actionButtons
                    }
                }
                .padding(.horizontal, 20)
                .padding(.top, 8)
                .padding(.bottom, 28)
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
    }

    private var copyBlock: some View {
        VStack(spacing: 8) {
            Text(GitL10n.confirmEyebrow(locale: effectiveLocale))
                .font(.system(size: 12, weight: .bold))
                .tracking(GoatL10n.tracking(for: 1, locale: effectiveLocale))
                .foregroundStyle(palette.foregroundMuted.color)

            Text(localizedCopy?.title ?? GitL10n.runOnDefaultBranchFallbackTitle(locale: effectiveLocale))
                .font(.title2.weight(.bold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)

            Text(localizedCopy?.description ?? GitL10n.chooseHowToContinue(locale: effectiveLocale))
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 12)
        .padding(.bottom, 8)
    }

    private var actionButtons: some View {
        VStack(spacing: 12) {
            GitSheetActionButton(
                localizedCopy?.continueLabel ?? GitL10n.continueAction(locale: effectiveLocale),
                systemImage: "arrow.right.circle",
                tone: .secondary,
                isDisabled: !viewModel.canContinueOnDefaultBranch
            ) {
                let model = viewModel
                dismissToThread()
                Task { _ = await model.continueOnDefaultBranch() }
            }

            GitSheetActionButton(
                GitL10n.featureBranchAndContinue(locale: effectiveLocale),
                systemImage: "arrow.branch",
                tone: .primary,
                isDisabled: !viewModel.canContinueOnFeatureBranch
            ) {
                let model = viewModel
                dismissToThread()
                Task { _ = await model.continueOnFeatureBranch() }
            }
        }
    }

    private func closeSheet() {
        if let navigator {
            navigator.goBack()
        } else {
            dismiss()
        }
    }

    private func dismissToThread() {
        if let navigator {
            navigator.presentations = []
        } else {
            dismiss()
        }
    }
}
