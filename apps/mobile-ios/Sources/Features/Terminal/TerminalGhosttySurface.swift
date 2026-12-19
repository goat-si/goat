#if canImport(UIKit) && canImport(GhosttyKit)
import SwiftUI
import UIKit

/// Adapts the RN GoatTerminalCoreView to SwiftUI; one task owns each subscription.
struct TerminalGhosttySurface: UIViewRepresentable {
    let sessionID: String
    let client: any GoatCoreClientProtocol
    let fontSize: Double
    let sharedGrid: TerminalDimensions
    let readOnly: Bool
    let focusRequest: Double
    let theme: TerminalThemeSpec
    let onInput: (String) -> Void
    let onResize: (TerminalDimensions) -> Void
    let onError: (String) -> Void
    let onCompositionHandler: ((() -> String)?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> GoatTerminalCoreView {
        let view = GoatTerminalCoreView()
        view.terminalKey = sessionID
        context.coordinator.onCompositionHandler = onCompositionHandler
        onCompositionHandler { [weak view] in view?.flushInputComposition(emit: false) ?? "" }
        context.coordinator.subscription.start(
            makeStream: { try await client.subscribeTerminalOutput(sessionID: sessionID) },
            receive: { [weak view] data in view?.writeOutput(data, reset: false) },
            fail: { message in onError(message) }
        )
        return view
    }

    func updateUIView(_ view: GoatTerminalCoreView, context: Context) {
        view.fontSize = fontSize
        view.sharedGrid = [sharedGrid.cols, sharedGrid.rows]
        view.readOnly = readOnly
        view.focusRequest = focusRequest
        view.appearanceScheme = theme.appearanceScheme
        view.backgroundColorHex = theme.background
        view.foregroundColorHex = theme.foreground
        view.mutedForegroundColorHex = theme.mutedForeground
        view.themeConfig = theme.ghosttyConfig
        view.onInput = { payload in if let data = payload["data"] as? String { onInput(data) } }
        view.onResize = { payload in
            guard let cols = payload["cols"] as? Int, let rows = payload["rows"] as? Int else { return }
            onResize(TerminalDimensions(cols: cols, rows: rows))
        }
    }

    static func dismantleUIView(_ view: GoatTerminalCoreView, coordinator: Coordinator) {
        coordinator.subscription.cancel()
        coordinator.onCompositionHandler?(nil)
        view.onInput = nil
        view.onResize = nil
    }

    final class Coordinator {
        let subscription = TerminalOutputSubscription()
        var onCompositionHandler: (((() -> String)?) -> Void)?
    }
}
#endif
