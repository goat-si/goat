import Foundation
import WebKit

/// One WebRTC connection of a call: its peer, its microphone and its sound. A new connection takes a new peer.
@MainActor
protocol LiveVoiceRtcPeer: AnyObject {
    var onEvent: ((LiveVoiceRtcEvent) -> Void)? { get set }
    func start()
    func send(_ command: LiveVoiceRtcCommand)
    /// Closes the connection and the microphone. Nothing is reported afterwards.
    func stop()
}

/// Runs the connection in a hidden web view of the system (RN LiveRtcMedia.tsx), so the app ships no WebRTC library.
@MainActor
final class LiveVoiceRtcWebPeer: NSObject, LiveVoiceRtcPeer {
    var onEvent: ((LiveVoiceRtcEvent) -> Void)?
    private(set) var webView: WKWebView?
    private let forwardsProviderEvents: Bool
    private let userScripts: [WKUserScript]

    /// Nil where the app may not open a microphone from a web view: the macOS test host.
    static func platformDefault(forwardsProviderEvents: Bool) -> (any LiveVoiceRtcPeer)? {
        #if os(iOS)
        return LiveVoiceRtcWebPeer(forwardsProviderEvents: forwardsProviderEvents)
        #else
        return nil
        #endif
    }

    init(forwardsProviderEvents: Bool, userScripts: [WKUserScript] = []) {
        self.forwardsProviderEvents = forwardsProviderEvents
        self.userScripts = userScripts
    }

    func start() {
        guard webView == nil else { return }
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.mediaTypesRequiringUserActionForPlayback = []
        configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
        #if os(iOS)
        configuration.allowsInlineMediaPlayback = true
        #endif
        userScripts.forEach(configuration.userContentController.addUserScript)
        configuration.userContentController.add(Relay(peer: self), name: LiveVoiceRtcPage.handlerName)
        let view = WKWebView(frame: CGRect(x: 0, y: 0, width: 1, height: 1), configuration: configuration)
        view.uiDelegate = self
        view.navigationDelegate = self
        webView = view
        attach(view)
        view.loadHTMLString(
            LiveVoiceRtcPage.html(forwardsProviderEvents: forwardsProviderEvents), baseURL: LiveVoiceRtcPage.origin
        )
    }

    func send(_ command: LiveVoiceRtcCommand) {
        guard let view = webView else { return }
        // Enabling the track does not start a capture that the system stopped. This does, and changes nothing otherwise.
        if command.mute == false { view.setMicrophoneCaptureState(.active) }
        Self.deliver(command, to: view)
    }

    func stop() {
        onEvent = nil
        guard let view = webView else { return }
        webView = nil
        view.configuration.userContentController.removeScriptMessageHandler(forName: LiveVoiceRtcPage.handlerName)
        view.uiDelegate = nil
        view.navigationDelegate = nil
        view.setMicrophoneCaptureState(.none)
        // The view lives until its page has closed the peer, and no longer.
        Self.deliver(LiveVoiceRtcCommand(stop: true), to: view) { view in
            view.stopLoading()
            #if os(iOS)
            view.removeFromSuperview()
            #endif
        }
    }

    private static func deliver(
        _ command: LiveVoiceRtcCommand, to view: WKWebView, then finish: (@MainActor (WKWebView) -> Void)? = nil
    ) {
        view.callAsyncJavaScript(
            "window.\(LiveVoiceRtcPage.receiver)?.(command)", arguments: ["command": command.json], in: nil, in: .page
        ) { _ in finish?(view) }
    }

    /// WebKit suspends a page that is in no window. This one is behind the app's content, invisible and untouchable.
    private func attach(_ view: WKWebView) {
        #if os(iOS)
        view.alpha = 0
        view.isUserInteractionEnabled = false
        view.accessibilityElementsHidden = true
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let scene = scenes.first { $0.activationState == .foregroundActive } ?? scenes.first
        let window = scene?.windows.first { !$0.isHidden && !($0 is VoiceOverlayWindow) } ?? scene?.windows.first
        window?.insertSubview(view, at: 0)
        #endif
    }

    private func receive(_ message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, message.frameInfo.securityOrigin.host == LiveVoiceRtcPage.host else { return }
        onEvent?((message.body as? String).flatMap(LiveVoiceRtcEvent.init) ?? .failed(nil))
    }

    /// The content controller keeps its handler. Holding the peer weakly here is what lets both go.
    private final class Relay: NSObject, WKScriptMessageHandler {
        private weak var peer: LiveVoiceRtcWebPeer?
        init(peer: LiveVoiceRtcWebPeer) { self.peer = peer }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            peer?.receive(message)
        }
    }
}

extension LiveVoiceRtcWebPeer: WKUIDelegate, WKNavigationDelegate {
    func webView(
        _ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin, initiatedByFrame frame: WKFrameInfo,
        type: WKMediaCaptureType, decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void
    ) {
        let grants = webView === self.webView && LiveVoiceRtcPage.grantsMicrophone(
            scheme: origin.protocol, host: origin.host, isMainFrame: frame.isMainFrame, isMicrophoneOnly: type == .microphone
        )
        decisionHandler(grants ? .grant : .deny)
    }

    func webView(
        _ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
        decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
    ) {
        decisionHandler(LiveVoiceRtcPage.allowsNavigation(to: action.request.url) ? .allow : .cancel)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: any Error) { onEvent?(.failed(nil)) }
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: any Error) {
        onEvent?(.failed(nil))
    }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { onEvent?(.failed(nil)) }
}

/// Why a connection did not get as far as an offer.
enum LiveVoiceRtcFailure: Error, Equatable {
    case unsupported
    case failed(LiveVoiceErrorCause?)
}

/// A peer together with what the call knows about it. Everything after the offer arrives in order on events.
@MainActor
final class LiveVoiceRtcCall {
    let transport: LiveVoiceV2Transport
    let events: AsyncStream<LiveVoiceRtcEvent>
    var isConnected = false
    var channel: LiveVoiceOpenAIChannel?
    private(set) var isCut = false
    private let peer: any LiveVoiceRtcPeer
    private let continuation: AsyncStream<LiveVoiceRtcEvent>.Continuation
    private var offer: Result<String, any Error>?
    private var waiter: CheckedContinuation<String, any Error>?

    init(peer: any LiveVoiceRtcPeer, transport: LiveVoiceV2Transport) {
        self.peer = peer
        self.transport = transport
        (events, continuation) = AsyncStream.makeStream()
    }

    func open(timeout: Duration = .seconds(20)) async throws -> String {
        peer.onEvent = { [weak self] in self?.receive($0) }
        peer.start()
        let deadline = Task { [weak self] in
            try await Task.sleep(for: timeout)
            self?.settle(.failure(LiveVoiceRtcFailure.failed(nil)))
        }
        defer { deadline.cancel() }
        return try await withCheckedThrowingContinuation { next in
            if let offer { next.resume(with: offer) } else { waiter = next }
        }
    }

    func send(_ command: LiveVoiceRtcCommand) { peer.send(command) }

    func setCut(_ cut: Bool) {
        guard cut != isCut else { return }
        isCut = cut
        peer.send(LiveVoiceRtcCommand(cut: cut))
    }

    func stop() {
        peer.stop()
        settle(.failure(CancellationError()))
        continuation.finish()
    }

    private func receive(_ event: LiveVoiceRtcEvent) {
        guard offer == nil else { continuation.yield(event); return }
        switch event {
        case .offer(let sdp): settle(.success(sdp))
        case .unsupported: settle(.failure(LiveVoiceRtcFailure.unsupported))
        case .failed(let cause): settle(.failure(LiveVoiceRtcFailure.failed(cause)))
        case .connected, .level, .interrupted, .channelOpen, .provider: break
        }
    }

    private func settle(_ result: Result<String, any Error>) {
        guard offer == nil else { return }
        offer = result
        waiter?.resume(with: result)
        waiter = nil
    }
}
