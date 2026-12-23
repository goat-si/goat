import SwiftUI

/// Keeps the header's scripts and terminals current while the thread is shown, and presents its Computer use history.
struct ThreadChromeLiveMenus: ViewModifier {
    @Bindable var chrome: ThreadChromeViewModel
    @Environment(\.goatPalette) private var palette

    func body(content: Content) -> some View {
        content
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in
                Task { await chrome.refreshMenus() }
            }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveTerminalsDidChange).receive(on: DispatchQueue.main)) { _ in
                Task { await chrome.refreshMenus() }
            }
            .sheet(item: $chrome.computerUseHistory) { history in
                ThreadComputerUseHistorySheet(model: history)
                    .environment(\.goatPalette, palette)
            }
    }
}
