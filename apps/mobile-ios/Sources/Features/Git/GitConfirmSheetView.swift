import SwiftUI

/// Native iOS sheet for RN `GitConfirmSheet.tsx` (default-branch push / PR confirmation).
public struct GitConfirmSheetView: View {
    @Environment(\.goatPalette) private var palette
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

    public var body: some View {
        VStack(spacing: 0) {
            GitSheetHeader(
                title: "Confirm action",
                closeAccessibilityLabel: "Close confirmation",
                onClose: closeSheet
            )

            ScrollView {
                VStack(spacing: 16) {
                    ThreadGitActionFailureBanner(thread: viewModel.thread, store: viewModel.feedbackStore)

                    if viewModel.status == nil, let errorMessage = viewModel.loadErrorMessage {
                        GitSheetLoadErrorCard(
                            title: "Could not load git status",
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
            Text("CONFIRM")
                .font(.system(size: 12, weight: .bold))
                .tracking(1)
                .foregroundStyle(palette.foregroundMuted.color)

            Text(viewModel.copy?.title ?? "Run action on default branch?")
                .font(.title2.weight(.bold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)

            Text(viewModel.copy?.description ?? "Choose how to continue.")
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
            GoatSecondaryButton(
                viewModel.copy?.continueLabel ?? "Continue",
                systemImage: "arrow.right.circle",
                isFullWidth: true,
                isDisabled: !viewModel.canContinueOnDefaultBranch
            ) {
                let model = viewModel
                dismissToThread()
                Task { _ = await model.continueOnDefaultBranch() }
            }

            GoatPrimaryButton(
                "Feature branch & continue",
                systemImage: "arrow.branch",
                isFullWidth: true,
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
