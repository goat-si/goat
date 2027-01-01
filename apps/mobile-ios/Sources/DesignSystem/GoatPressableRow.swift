import SwiftUI

extension View {
    /// Opens a list row on tap and shows the press. For a row that holds buttons of its own, which a Button around it would take over.
    func goatPressableRow(onOpen: @escaping () -> Void) -> some View { modifier(GoatPressableRow(onOpen: onOpen)) }
}

private struct GoatPressableRow: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let onOpen: () -> Void
    @State private var isPressed = false
    @State private var press: Task<Void, Never>?

    func body(content: Content) -> some View {
        content
            .background {
                if isPressed {
                    RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.rowSelected.color).padding(.horizontal, 8)
                }
            }
            .contentShape(Rectangle())
            .onTapGesture(perform: onOpen)
            .onLongPressGesture(minimumDuration: .infinity, perform: {}, onPressingChanged: pressing)
            .onDisappear { pressing(false) }
    }

    /// A finger that starts to scroll is on the row for a moment, too.
    private func pressing(_ isDown: Bool) {
        press?.cancel()
        guard isDown else { return isPressed = false }
        press = Task {
            try? await Task.sleep(for: .milliseconds(60))
            if !Task.isCancelled { isPressed = true }
        }
    }
}
