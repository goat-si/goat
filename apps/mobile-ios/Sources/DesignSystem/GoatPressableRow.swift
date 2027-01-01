import SwiftUI

extension View {
    /// Opens a list row on tap and shows the press. For a row that holds buttons of its own, which a Button around it would take over.
    func goatPressableRow(onOpen: @escaping () -> Void) -> some View { modifier(GoatPressableRow(onOpen: onOpen)) }
}

private struct GoatPressableRow: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let onOpen: () -> Void
    @State private var isPressed = false
    @State private var change: Task<Void, Never>?
    @State private var hasOpened = false

    func body(content: Content) -> some View {
        content
            .background {
                if isPressed {
                    RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.rowSelected.color).padding(.horizontal, 8)
                }
            }
            .contentShape(Rectangle())
            .onTapGesture {
                // A list reports a quick tap as pressed and released at once, so the tap itself shows the press.
                hasOpened = true
                show(true)
                show(false, after: .milliseconds(300))
                onOpen()
            }
            .onLongPressGesture(minimumDuration: .infinity, perform: {}) { isDown in
                // A finger that starts to scroll is on the row for a moment, too.
                if isDown {
                    hasOpened = false
                    show(true, after: .milliseconds(60))
                } else if !hasOpened {
                    // The release can also come after the tap, which takes its highlight away itself.
                    show(false)
                }
            }
            .onDisappear { show(false) }
    }

    private func show(_ pressed: Bool, after delay: Duration? = nil) {
        change?.cancel()
        guard let delay else { return isPressed = pressed }
        change = Task {
            try? await Task.sleep(for: delay)
            if !Task.isCancelled { isPressed = pressed }
        }
    }
}
