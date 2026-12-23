#if canImport(WebKit)
import Foundation

/// The full-screen route of one app, as the copies in the feed and on that route use it.
@MainActor
struct ThreadMcpAppScreen {
    let isAvailable: () -> Bool
    let open: () -> Bool
    let close: () -> Void

    init(isAvailable: @escaping () -> Bool, open: @escaping () -> Bool, close: @escaping () -> Void) {
        self.isAvailable = isAvailable
        self.open = open
        self.close = close
    }

    init(navigator: GoatNavigator, route: GoatRoute, viewModel: ThreadDetailViewModel) {
        self.init(
            // Nothing may cover the thread, and nothing in it may wait for the person (RN McpAppWebView.tsx:570-577).
            isAvailable: { [weak navigator, weak viewModel] in
                guard let navigator, let viewModel else { return false }
                return navigator.presentations.isEmpty && navigator.canOpen(route.name) && !Self.needsPerson(viewModel)
            },
            open: { [weak navigator] in navigator?.navigate(route) ?? false },
            // Only the app's own layer goes, never one that opened above it.
            close: { [weak navigator] in
                if let navigator, navigator.presentations.last?.root == route { navigator.dismissPresentation() }
            }
        )
    }

    static func route(environmentID: String?, threadID: String, itemID: String) -> GoatRoute? {
        guard let environmentID, !environmentID.isEmpty, !threadID.isEmpty, !itemID.isEmpty else { return nil }
        return .threadMcpApp(GoatThreadRef(environmentId: environmentID, threadId: threadID), itemId: itemID)
    }

    static func needsPerson(_ viewModel: ThreadDetailViewModel) -> Bool {
        viewModel.hasOpenApproval || viewModel.hasOpenUserInputRequest
    }
}

/// Moving an app between the feed and the full screen. WebKit reloads a document that moves, so the copy that goes wraps up
/// first and the other place starts a new one (RN McpAppWebView.tsx:201).
extension ThreadMcpAppRuntime {
    /// The app's own `ui/request-display-mode`. Answers with the mode it ends up in.
    func changeDisplayMode(to mode: ThreadMcpAppDisplayMode, generation requested: Int) async -> ThreadMcpAppDisplayMode {
        guard generation == requested else { return displayMode }
        switch (mode, displayMode) {
        case (.fullscreen, .inline):
            return await openFullscreen() ? .fullscreen : .inline
        case (.inline, .fullscreen):
            guard await wrapUp(generation: requested) else { return .fullscreen }
            screen?.close()
            return .inline
        default:
            return displayMode
        }
    }

    /// The full-screen button and the app's own request. False when the app stays in the feed.
    @discardableResult
    func openFullscreen() async -> Bool {
        guard displayMode == .inline, !isShownFullscreen, let screen, screen.isAvailable() else { return false }
        let current = generation
        let hadDocument = coordinator != nil
        if hadDocument {
            guard await wrapUp(generation: current) else { return false }
        }
        // An approval or another screen can arrive while the app wraps up. Its document has ended, so it loads again here.
        guard screen.isAvailable(), screen.open() else {
            // The app's own request runs in a task that ends with its document, so the load needs one of its own.
            if hadDocument { await Task { await start() }.value }
            return false
        }
        stop(sendTeardown: false)
        isShownFullscreen = true
        return true
    }

    /// The route opened without the button or the app asking, by a link. The feed lets its document go as well.
    func routeOpened() {
        guard displayMode == .inline, !isShownFullscreen else { return }
        stop()
        isShownFullscreen = true
    }

    /// The route closed, so the feed shows the app again, once the copy that was there has saved its work.
    /// A link can open the route again in the meantime.
    func returnFromFullscreen(isActive: @autoclosure () -> Bool, isPresented: @autoclosure () -> Bool = false) async {
        guard isShownFullscreen else { return }
        if let copy = Self.fullscreenCopy, copy.reference == reference { await copy.leave() }
        guard !isPresented() else { return }
        isShownFullscreen = false
        if isActive() { await start() }
    }

    private func leave() async {
        if await wrapUp(generation: generation) { stop(sendTeardown: false) }
    }
}
#endif
