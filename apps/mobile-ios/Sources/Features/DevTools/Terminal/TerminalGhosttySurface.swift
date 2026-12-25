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
    /// A new positive value reads the visible output (RN captureRequest, ThreadTerminalRouteScreen.tsx:214-220).
    var captureRequest: Double = 0
    var onCapture: (String) -> Void = { _ in }
    let onInput: (String) -> Void
    let onQueryReply: (String) -> Void
    let onResize: (TerminalDimensions) -> Void
    var onFontSizeChange: ((Double) -> Void)? = nil
    var onPinchPreview: (Double?) -> Void = { _ in }
    let onError: (String) -> Void
    var linkActions: ((URL) async -> [TerminalLinkAction])? = nil
    var onLifecycleEvent: (@MainActor (LiveTerminalLifecycleEvent) -> Void)? = nil
    let onCompositionHandler: ((() -> String)?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> GoatTerminalCoreView {
        let view = GoatTerminalCoreView()
        view.terminalKey = sessionID
        context.coordinator.onCompositionHandler = onCompositionHandler
        onCompositionHandler { [weak view] in view?.flushInputComposition(emit: false) ?? "" }
        let lifecycleHandler = onLifecycleEvent
        let replay = TerminalReplayControl { [weak view] answers in view?.answersQueries = answers }
        context.coordinator.replay = replay
        context.coordinator.subscription.startResilient(
            sessionID: sessionID,
            client: client,
            receive: { [weak view] data, reset in
                replay.receivedOutput()
                view?.writeOutput(data, reset: reset)
            },
            onLifecycleEvent: { event in
                replay.received(event)
                lifecycleHandler?(event)
            },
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
        view.onQueryReply = onQueryReply
        view.linkActions = linkActions
        view.onFontSizeChange = onFontSizeChange.map { change in { change(Double($0)) } }
        view.onPinchPreview = { size in onPinchPreview(size.map(Double.init)) }
        view.onResize = { payload in
            guard let cols = payload["cols"] as? Int, let rows = payload["rows"] as? Int else { return }
            onResize(TerminalDimensions(cols: cols, rows: rows))
        }
        // The view answers inside this update; hand the text over on the next main-queue turn so no state changes
        // during the update. The handler is set before the request that fires it.
        view.onCapture = { payload in
            let text = payload["text"] as? String ?? ""
            DispatchQueue.main.async { onCapture(text) }
        }
        view.captureRequest = captureRequest
    }

    static func dismantleUIView(_ view: GoatTerminalCoreView, coordinator: Coordinator) {
        coordinator.subscription.cancel()
        coordinator.replay?.stop()
        view.answersQueries = false
        view.onQueryReply = nil
        view.linkActions = nil
        coordinator.onCompositionHandler?(nil)
        view.onInput = nil
        view.endPinch()
        view.onFontSizeChange = nil
        view.onPinchPreview = nil
        view.onResize = nil
        view.onCapture = nil
    }

    final class Coordinator {
        let subscription = TerminalOutputSubscription()
        var replay: TerminalReplayControl?
        var onCompositionHandler: (((() -> String)?) -> Void)?
    }
}
#endif
