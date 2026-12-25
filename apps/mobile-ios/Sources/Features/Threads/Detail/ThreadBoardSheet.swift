import SwiftUI

/// The Board as RN's bottom sheet (`MobileBoardSheet.tsx:39-90`): grabber, "Board" with a close button, and a
/// tap on the dimmed thread or a swipe down closes it. A phone sheet is full width; a window at least 600 wide gets
/// RN's centered card, at most 880 wide (`adaptive-viewport.ts:568-579`).
struct ThreadBoardSheet: View {
    #if os(iOS)
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    #endif
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @State private var planEditor: ThreadBoardPlanEditorModel?
    @State private var threadToOpen: GoatThreadRef?
    let viewModel: ThreadBoardViewModel
    let window: ThreadWindowMetrics?
    let onClose: () -> Void

    var body: some View {
        #if os(iOS)
        let frame = window.map {
            ThreadBoardSheetFrame.derive(window: $0, verticalCompact: verticalSizeClass == .compact)
        }
        if let frame, let width = frame.cardWidth, let window {
            board
                .frame(width: width, height: window.safeHeight * frame.heightFraction)
                .presentationSizing(.form.fitted(horizontal: true, vertical: true))
                .presentationDragIndicator(.visible)
        } else {
            board
                .presentationDetents([.custom(ThreadBoardSheetDetent.self)])
                .presentationDragIndicator(.visible)
        }
        #else
        board
        #endif
    }

    private var board: some View {
        ThreadBoardScreenView(viewModel: viewModel, onClose: onClose)
            .overlay(alignment: .topTrailing) { editPlanButton }
            .environment(\.threadBoardOpenThread, openMemberThread)
            .modifier(ThreadBoardLiveWorkLifecycle(viewModel: viewModel))
            .task(id: viewModel.snapshot?.boardID) { await viewModel.refreshPlanAccess() }
            .sheet(item: $planEditor) { editor in
                ThreadBoardPlanEditorView(model: editor)
                    .environment(\.goatPalette, palette)
            }
            // RN closes the board before it pushes the thread (MobileBoardRescue.tsx onBeforeNavigate).
            .onDisappear {
                guard let ref = threadToOpen else { return }
                threadToOpen = nil
                _ = navigator?.openLinkedThread(ref)
            }
    }

    private var openMemberThread: (@MainActor (ThreadBoardLiveWorkTarget) -> Void)? {
        guard navigator != nil else { return nil }
        return { target in
            threadToOpen = GoatThreadRef(environmentId: target.environmentID, threadId: target.threadID)
            onClose()
        }
    }

    /// Sits in the board's header row, left of Close, so a board without a plan can still get one.
    @ViewBuilder private var editPlanButton: some View {
        if viewModel.canEditPlan {
            Button { planEditor = viewModel.makePlanEditor() } label: {
                Text(GoatL10n.sourceText("Edit plan", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .padding(.top, 8)
            .padding(.trailing, GoatTokens.Layout.screenHorizontalPadding + GoatTokens.Layout.minTouchTarget + 10)
        }
    }
}

/// Keeps Manage live work current while it is open, and shows its confirmation and notices.
private struct ThreadBoardLiveWorkLifecycle: ViewModifier {
    let viewModel: ThreadBoardViewModel

    func body(content: Content) -> some View {
        if let liveWork = viewModel.liveWork {
            let shown = liveWork.isManaging ? viewModel.visibleMembers.map(\.id) : []
            content
                .modifier(ThreadBoardLiveWorkDialogs(model: liveWork))
                .task(id: shown) { await refresh(liveWork) }
                .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in
                    guard liveWork.isManaging else { return }
                    Task { await refresh(liveWork) }
                }
        } else {
            content
        }
    }

    private func refresh(_ liveWork: ThreadBoardLiveWorkModel) async {
        guard let boardID = viewModel.snapshot?.boardID else { return }
        await liveWork.refresh(boardID: boardID, memberIDs: viewModel.visibleMembers.map(\.id))
    }
}

#if os(iOS)
/// The phone sheet's height: 62% of the sheet's safe height, the whole of it when the window is short.
struct ThreadBoardSheetDetent: CustomPresentationDetent {
    static func height(in context: Context) -> CGFloat? {
        (context.verticalSizeClass == .compact ? 1 : 0.62) * context.maxDetentValue
    }
}
#endif
