import SwiftUI

/// The Board as RN's bottom sheet (`MobileBoardSheet.tsx:39-90`): grabber, "Board" with a close button, and a
/// tap on the dimmed thread or a swipe down closes it. A phone sheet is full width; a window at least 600 wide gets
/// RN's centered card, at most 880 wide (`adaptive-viewport.ts:568-579`).
struct ThreadBoardSheet: View {
    #if os(iOS)
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    #endif
    let viewModel: ThreadBoardViewModel
    let window: ThreadWindowMetrics?
    let onClose: () -> Void

    var body: some View {
        #if os(iOS)
        let frame = window.map {
            ThreadBoardSheetFrame.derive(window: $0, verticalCompact: verticalSizeClass == .compact)
        }
        if let frame, let width = frame.cardWidth, let window {
            ThreadBoardScreenView(viewModel: viewModel, onClose: onClose)
                .frame(width: width, height: window.safeHeight * frame.heightFraction)
                .presentationSizing(.form.fitted(horizontal: true, vertical: true))
                .presentationDragIndicator(.visible)
        } else {
            ThreadBoardScreenView(viewModel: viewModel, onClose: onClose)
                .presentationDetents([.custom(ThreadBoardSheetDetent.self)])
                .presentationDragIndicator(.visible)
        }
        #else
        ThreadBoardScreenView(viewModel: viewModel, onClose: onClose)
        #endif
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
