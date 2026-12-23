import SwiftUI

/// Presentation and column-width rules matching RN `ModalSheet.tsx:26-32`,
/// `AdaptiveSheetContainer.tsx:34-36, 86`, `adaptive-viewport.ts:365-377`,
/// and `NewTerminalSheet.tsx:99-107`.
public enum NewTerminalSheetPresentation: Sendable, Equatable {
    /// RN `ModalSheet.tsx:26-32` uses UIKit `formSheet` with no grabber / drag indicator.
    public static let showsDragIndicator = false

    /// RN `adaptive-viewport.ts:366` (`SHEET_FORM_MAX_WIDTH = 560`).
    public static let formColumnMaxWidth: CGFloat = 560

    /// RN `adaptive-viewport.ts:375` (`paneWidth < 600` stays full width).
    public static let widePaneMinWidth: CGFloat = 600

    /// RN `adaptive-viewport.ts:376` (`paneWidth - 32` horizontal margin inside a wide pane).
    public static let widePaneHorizontalMargin: CGFloat = 32

    /// RN `ModalSheet.tsx:29` (`allowSwipeDismissal={ios}`) and `NewTerminalSheet.tsx:99-107`:
    /// swipe-to-dismiss remains enabled even while `threadEnvironment.create` is in flight;
    /// `markDismissed()` suppresses navigation if creation settles after the sheet closes.
    public static func allowsInteractiveDismiss(isCreating: Bool) -> Bool {
        _ = isCreating
        return true
    }

    /// RN `adaptive-viewport.ts:365-377` (`deriveSheetContentWidth(width, "form")`):
    /// returns `nil` (full width) below `600pt`, or `min(560, paneWidth - 32)` on wide panes.
    public static func contentColumnMaxWidth(forPaneWidth paneWidth: CGFloat) -> CGFloat? {
        guard paneWidth.isFinite, paneWidth >= widePaneMinWidth else {
            return nil
        }
        return min(formColumnMaxWidth, paneWidth - widePaneHorizontalMargin)
    }
}

/// Native SwiftUI sheet for launching a terminal on any paired or linked machine
/// (`apps/mobile/src/features/terminal/NewTerminalSheet.tsx`).
public struct NewTerminalSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @State private var viewModel: NewTerminalSheetViewModel

    private let onClose: (@MainActor () -> Void)?

    public init(
        workspace: WorkspaceViewModel,
        onClose: (@MainActor () -> Void)? = nil
    ) {
        let draftAllowed = workspace.navigator.registry.canDraw(.thread(.draft(GoatThreadDraft())))
        let closeCallback = onClose
        let vm = NewTerminalSheetViewModel(
            client: workspace.client,
            canOpenNewThreadDraft: draftAllowed,
            onClose: {
                closeCallback?()
            },
            onOpenTerminal: { [weak workspace] ref, target in
                if let workspace, workspace.navigator.canOpen(.threadTerminal) {
                    workspace.navigator.navigate(.threadTerminal(ref, terminal: target))
                }
            },
            onOpenNewThreadDraft: { [weak workspace] draft in
                workspace?.navigator.selectDetail(.thread(.draft(draft)))
            }
        )
        self._viewModel = State(initialValue: vm)
        self.onClose = onClose
    }

    public init(
        viewModel: NewTerminalSheetViewModel,
        onClose: (@MainActor () -> Void)? = nil
    ) {
        self._viewModel = State(initialValue: viewModel)
        self.onClose = onClose
    }

    public var body: some View {
        NavigationStack {
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(palette.sheet.color.ignoresSafeArea())
                #if os(iOS)
                .navigationBarTitleDisplayMode(.inline)
                #endif
                .toolbar {
                    ToolbarItem(placement: .principal) {
                        Text(TerminalL10n.string(.newTitle))
                            .font(.headline)
                            .foregroundStyle(palette.foreground.color)
                            .accessibilityAddTraits(.isHeader)
                    }
                    ToolbarItem(placement: .primaryAction) {
                        Button(action: closeFromToolbar) {
                            Image(systemName: "xmark")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(palette.icon.color)
                        }
                        .accessibilityLabel(GoatL10n.string(.actionClose))
                    }
                }
        }
        .presentationDetents([.large])
        .presentationDragIndicator(NewTerminalSheetPresentation.showsDragIndicator ? .visible : .hidden)
        .interactiveDismissDisabled(
            !NewTerminalSheetPresentation.allowsInteractiveDismiss(isCreating: viewModel.isCreating)
        )
        #if os(iOS)
        .presentationSizing(.form)
        #endif
        .task {
            if viewModel.loadState == .idle {
                await viewModel.load()
            }
        }
        .onChange(of: viewModel.didRequestClose) { _, shouldClose in
            if shouldClose {
                dismiss()
            }
        }
        .onAppear {
            viewModel.markPresented()
        }
        .onDisappear {
            viewModel.markDismissed()
        }
    }

    @ViewBuilder
    private var content: some View {
        GeometryReader { proxy in
            let columnMaxWidth = NewTerminalSheetPresentation.contentColumnMaxWidth(
                forPaneWidth: proxy.size.width
            )
            Group {
                switch viewModel.loadState {
                case .idle, .loading:
                    GoatLoadingSkeletonView(label: TerminalL10n.string(.loadingMachines))

                case .unattached:
                    NewTerminalUnattachedView()

                case .failed(let message):
                    GoatErrorStateView(
                        title: TerminalL10n.string(.machinesFailed),
                        message: message,
                        onRetry: {
                            Task {
                                await viewModel.load()
                            }
                        }
                    )

                case .loaded:
                    loadedContent(columnMaxWidth: columnMaxWidth)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func loadedContent(columnMaxWidth: CGFloat?) -> some View {
        @Bindable var bindable = viewModel
        return VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    if viewModel.showsMachineNotice, let notice = viewModel.noticeMessage {
                        NewTerminalMachineNoticeView(
                            message: notice,
                            primaryEnvironmentId: viewModel.primaryEnvironmentId,
                            options: viewModel.noticeMachineOptions,
                            canRetry: viewModel.canRetryExecutionSettings,
                            isChoosing: $bindable.isChoosingNoticeMachine,
                            onPick: { id in
                                viewModel.pickMachineFromNotice(id: id)
                            },
                            onRetry: {
                                Task {
                                    await viewModel.retryExecutionSettings()
                                }
                            }
                        )
                    }

                    if viewModel.showsNewThreadAction, let actionTitle = viewModel.newThreadActionTitle {
                        NewTerminalMachineActionButton(title: actionTitle) {
                            viewModel.openNewThreadOnSelectedMachine()
                        }
                    }

                    if viewModel.isSearchVisible {
                        GoatSearchField(TerminalL10n.string(.searchMachines), text: $bindable.query)
                            .autocorrectionDisabled()
                            #if os(iOS)
                            .textInputAutocapitalization(.never)
                            #endif
                    }

                    if !viewModel.recentMachines.isEmpty {
                        sectionLabel(TerminalL10n.string(.recent))
                        ForEach(viewModel.recentMachines) { row in
                            NewTerminalMachineRow(row: row) {
                                viewModel.pickMachine(id: row.id, label: row.label)
                            }
                        }
                    }

                    if viewModel.hasMachines {
                        sectionLabel(viewModel.othersSectionTitle)
                    }

                    ForEach(viewModel.otherMachines) { row in
                        NewTerminalMachineRow(row: row) {
                            viewModel.pickMachine(id: row.id, label: row.label)
                        }
                    }

                    if viewModel.hasNoSearchMatches {
                        Text(viewModel.noSearchMatchesMessage)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.vertical, 8)
                    }

                    if viewModel.isSelectedMachineOnline, let machineLabel = viewModel.selectedMachineLabel {
                        sectionLabel(TerminalL10n.format(.folderOn, machineLabel))

                        NewTerminalFolderChipsLayout(spacing: 8) {
                            ForEach(viewModel.folderChips) { chip in
                                NewTerminalFolderChip(
                                    label: chip.label,
                                    isSelected: viewModel.isFolderChipSelected(chip)
                                ) {
                                    viewModel.selectFolder(chip.path)
                                }
                            }
                        }

                        NewTerminalCustomFolderField(text: $bindable.customFolder)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .padding(.bottom, 24)
                .frame(maxWidth: columnMaxWidth ?? .infinity, alignment: .leading)
                .frame(maxWidth: .infinity, alignment: .center)
            }
            .scrollDismissesKeyboard(.interactively)

            NewTerminalFooterBar(
                message: viewModel.footerMessage,
                summary: viewModel.footerSummary,
                openButtonTitle: viewModel.openButtonTitle,
                isCreating: viewModel.isCreating,
                isDisabled: viewModel.isOpenButtonDisabled,
                columnMaxWidth: columnMaxWidth,
                onOpen: {
                    Task {
                        await viewModel.openTerminal()
                    }
                }
            )
        }
    }

    private func sectionLabel(_ title: String) -> some View {
        Text(title)
            .font(.footnote)
            .foregroundStyle(palette.foregroundMuted.color)
            .padding(.top, 8)
    }

    private func closeFromToolbar() {
        viewModel.markDismissed()
        onClose?()
        dismiss()
    }
}
