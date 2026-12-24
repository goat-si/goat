import SwiftUI
#if os(iOS)
import UIKit
#endif

/// Branch / base-branch picker for an active new-thread draft
/// (RN `NewTaskBranchPickerRouteScreen` & `BranchPickerScreen`, `NewTaskContextPickerScreens.tsx:363-697`).
public struct NewTaskBranchScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Bindable private var flow: NewTaskFlowStore
    private let onBack: () -> Void

    @State private var model: NewTaskBranchListModel
    @State private var isScreenVisible = false
    @State private var checkoutErrorAlert: String?
    @FocusState private var isSearchFocused: Bool

    public init(
        flow: NewTaskFlowStore,
        onBack: @escaping () -> Void
    ) {
        self.flow = flow
        self.onBack = onBack
        _model = State(initialValue: NewTaskBranchListModel(flow: flow))
    }

    private var queryBinding: Binding<String> {
        Binding(
            get: { model.query },
            set: { model.updateQuery($0) }
        )
    }

    private var startFromOriginBinding: Binding<Bool> {
        Binding(
            get: { model.startFromOrigin },
            set: { model.setStartFromOrigin($0) }
        )
    }

    private var checkoutAlertPresented: Binding<Bool> {
        Binding(
            get: { checkoutErrorAlert != nil },
            set: { presented in
                if !presented { checkoutErrorAlert = nil }
            }
        )
    }

    private var activeCheckoutError: String? {
        model.resolvedDraftId.flatMap { flow.checkoutErrors[$0] }
    }

    public var body: some View {
        ScrollView {
            VStack(spacing: GoatTokens.Layout.sectionSpacing) {
                if model.showsStartFromRemote {
                    startFromRemoteCard
                }

                if model.isCheckingOut {
                    checkoutProgressRow
                }

                if let name = model.creatableBranchName {
                    NewTaskCreateBranchRow(name: name, isBusy: model.isCheckingOut) { create() }
                }

                if let emptyState = model.emptyState {
                    emptyStateView(emptyState)
                } else {
                    branchesCard
                    if model.isLoadingMore {
                        ProgressView()
                            .tint(palette.iconMuted.color)
                            .padding(.vertical, 12)
                    } else if let errorMessage = model.errorMessage {
                        VStack(spacing: 8) {
                            Text(errorMessage)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .multilineTextAlignment(.center)
                            GoatSecondaryButton(GoatL10n.sourceText("Try again")) {
                                Task { await model.loadNextPage() }
                            }
                        }
                        .padding(.vertical, 12)
                    }
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 16)
            .padding(.bottom, 24)
        }
        .scrollIndicators(.hidden)
        #if os(iOS)
        .scrollDismissesKeyboard(.interactively)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .safeAreaInset(edge: .bottom, spacing: 0) {
            searchField
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.top, 8)
                .padding(.bottom, 10)
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .background {
            #if os(iOS)
            InteractivePopGestureController(isDisabled: model.isCheckingOut)
            #endif
        }
        .navigationTitle(model.navigationTitle)
        .navigationBarBackButtonHidden(model.isCheckingOut)
        .refreshable {
            await model.refresh()
        }
        .task(id: model.targetKey) {
            await flow.reloadIfNeeded()
            await model.loadInitial()
        }
        .onAppear {
            isScreenVisible = true
        }
        .onDisappear {
            isScreenVisible = false
        }
        .onChange(of: activeCheckoutError) { _, newError in
            guard isScreenVisible, let newError, !newError.isEmpty else { return }
            checkoutErrorAlert = newError
        }
        .alert(GoatL10n.sourceText("Could not switch branch"), isPresented: checkoutAlertPresented) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) {
                checkoutErrorAlert = nil
            }
        } message: {
            Text(checkoutErrorAlert ?? GoatL10n.sourceText("The branch could not be checked out."))
        }
        // RN "{machine} stays on its branch" (NewTaskContextPickerScreens.tsx:402-418) and other flow alerts.
        .alert(flow.alert?.title ?? "", isPresented: Binding(get: { flow.alert != nil }, set: { if !$0 { flow.alert = nil } })) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) { flow.alert = nil }
        } message: {
            if let message = flow.alert?.message { Text(message) }
        }
    }

    // MARK: - Search Field

    private var searchField: some View {
        let style = GoatChromeStyleResolver.searchField(palette: palette, isEnabled: !model.isCheckingOut)
        let showsClear = !model.query.isEmpty
        return HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(style.icon.color)
                .accessibilityHidden(true)

            TextField(
                GoatL10n.sourceText("Find a branch"),
                text: queryBinding,
                prompt: Text(GoatL10n.sourceText("Find a branch"))
                    .foregroundStyle(style.placeholder.color)
            )
            .font(GoatTokens.Typography.body)
            .foregroundStyle(style.text.color)
            .textFieldStyle(.plain)
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
            .autocorrectionDisabled()
            .tint(palette.focus.color)
            .focused($isSearchFocused)
            .disabled(model.isCheckingOut)
            .accessibilityLabel(GoatL10n.sourceText("Find a branch"))
            .frame(maxWidth: .infinity, minHeight: GoatChromeMetrics.minimumTouchTarget, alignment: .leading)

            if showsClear && !model.isCheckingOut {
                Button {
                    model.updateQuery("")
                    isSearchFocused = true
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 15))
                        .foregroundStyle(style.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel(GoatL10n.sourceText("Clear branch search"))
            }
        }
        .padding(.leading, 14)
        .padding(.trailing, showsClear ? 4 : 14)
        .frame(minHeight: GoatChromeMetrics.minimumTouchTarget)
        .background(
            Capsule()
                .fill(palette.card.color)
                .shadow(color: Color.black.opacity(palette.screen.relativeLuminance < 0.18 ? 0.30 : 0.06), radius: 10, x: 0, y: 4)
        )
        .overlay(
            Capsule()
                .strokeBorder(style.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .contentShape(Capsule())
        .onTapGesture {
            if !model.isCheckingOut {
                isSearchFocused = true
            }
        }
    }

    // MARK: - Worktree Header Toggle & Checkout Progress

    private var startFromRemoteCard: some View {
        Toggle(isOn: startFromOriginBinding) {
            Text(GoatL10n.sourceText("Start from remote"))
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
        }
        .tint(palette.primary.color)
        .disabled(model.isCheckingOut)
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(minHeight: 52)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }

    private var checkoutProgressRow: some View {
        let label: String = if let branchName = model.checkingOutBranchName, !branchName.isEmpty {
            GoatL10n.sourceText("Switching to \(branchName)…")
        } else {
            GoatL10n.sourceText("Switching branch…")
        }
        return HStack(spacing: 12) {
            ProgressView()
                .controlSize(.small)
                .tint(palette.iconMuted.color)
            Text(label)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .accessibilityElement(children: .combine)
    }

    // MARK: - Branch List & Empty State

    private var branchesCard: some View {
        let visible = model.visibleBranches
        return LazyVStack(spacing: 0) {
            ForEach(Array(visible.enumerated()), id: \.element.id) { index, branch in
                if index > 0 {
                    Rectangle()
                        .fill(palette.hairlineColor)
                        .frame(height: GoatTokens.Layout.hairlineWidth)
                }
                branchRow(branch)
                    .onAppear {
                        if model.shouldLoadMore(for: branch) {
                            Task { await model.loadNextPage() }
                        }
                    }
            }
        }
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }

    private func branchRow(_ branch: NewTaskBranchRef) -> some View {
        let badge = model.badge(for: branch)
        let isSelected = model.isSelected(branch)
        let isSwitchingRow = model.isCheckingOut && model.checkingOutBranchName == branch.name
        return Button {
            select(branch)
        } label: {
            HStack(spacing: 12) {
                Image(systemName: "arrow.triangle.branch")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 24, height: 24)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 2) {
                    Text(branch.name)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)

                    if let badge {
                        Text(badge)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                if isSwitchingRow {
                    ProgressView()
                        .controlSize(.small)
                } else if isSelected {
                    Image(systemName: "checkmark")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .frame(minHeight: 56)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(model.isCheckingOut)
        .accessibilityLabel(badge.map { "\(branch.name), \($0)" } ?? branch.name)
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : [.isButton])
    }

    private func emptyStateView(_ state: NewTaskBranchEmptyState) -> some View {
        VStack(spacing: 12) {
            if state == .loading {
                ProgressView()
                    .tint(palette.iconMuted.color)
            }
            Text(state.message)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
            if state.showsRetryButton {
                GoatSecondaryButton(GoatL10n.sourceText("Try again")) {
                    Task { await model.retry() }
                }
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 24)
        .padding(.vertical, 48)
    }

    // MARK: - Selection

    private func create() {
        guard !model.isCheckingOut else { return }
        haptics?.selectionTick()
        Task {
            if await model.createBranch(), isScreenVisible { onBack() }
        }
    }

    private func select(_ branch: NewTaskBranchRef) {
        guard !model.isCheckingOut else { return }
        haptics?.selectionTick()
        Task {
            let succeeded = await model.selectBranch(branch)
            guard isScreenVisible else { return }
            if succeeded {
                onBack()
            } else if let draftId = model.resolvedDraftId,
                      let error = flow.checkoutErrors[draftId] {
                checkoutErrorAlert = error.isEmpty ? GoatL10n.sourceText("The branch could not be checked out.") : error
            }
        }
    }
}

#if os(iOS)
/// Disables the hosting `UINavigationController`'s interactive pop gesture while a branch checkout is in flight,
/// restoring its prior enabled state once the checkout ends or when the view disappears.
private struct InteractivePopGestureController: UIViewControllerRepresentable {
    let isDisabled: Bool

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIViewController(context: Context) -> HostViewController {
        let controller = HostViewController()
        controller.onDisappear = { [weak coordinator = context.coordinator] in
            coordinator?.restore()
        }
        return controller
    }

    func updateUIViewController(_ uiViewController: HostViewController, context: Context) {
        context.coordinator.apply(isDisabled: isDisabled, from: uiViewController)
    }

    static func dismantleUIViewController(_ uiViewController: HostViewController, coordinator: Coordinator) {
        coordinator.restore()
    }

    final class HostViewController: UIViewController {
        var onDisappear: (() -> Void)?

        override func viewWillDisappear(_ animated: Bool) {
            super.viewWillDisappear(animated)
            onDisappear?()
        }
    }

    @MainActor
    final class Coordinator {
        private weak var gestureRecognizer: UIGestureRecognizer?
        private var previousEnabledState: Bool?

        func apply(isDisabled: Bool, from viewController: UIViewController) {
            guard let recognizer = viewController.navigationController?.interactivePopGestureRecognizer else {
                if !isDisabled { restore() }
                return
            }
            if isDisabled {
                if gestureRecognizer !== recognizer {
                    restore()
                    gestureRecognizer = recognizer
                    previousEnabledState = recognizer.isEnabled
                }
                recognizer.isEnabled = false
            } else {
                restore()
            }
        }

        func restore() {
            if let recognizer = gestureRecognizer {
                recognizer.isEnabled = previousEnabledState ?? true
            }
            gestureRecognizer = nil
            previousEnabledState = nil
        }
    }
}
#endif
