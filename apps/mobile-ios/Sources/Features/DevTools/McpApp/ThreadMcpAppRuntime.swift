#if canImport(WebKit)
import Foundation
import SwiftUI

@MainActor
protocol ThreadMcpAppConfirmationPresenter {
    func present(_ request: ThreadMcpAppConfirmation, completion: @escaping @MainActor (Bool) -> Void) -> Bool
    func dismiss(id: UUID)
}

@MainActor
final class ThreadMcpAppRuntime: ObservableObject {
    enum Status: Equatable { case loading, ready, closed, navigated, failed(String) }
    @Published var status: Status = .loading
    /// The app's frame has loaded; until then the mounted web view shows the loading state (RN `loaded`, `McpAppWebView.tsx:755`).
    @Published private(set) var loaded = false
    @Published var height: CGFloat
    @Published var confirmation: ThreadMcpAppConfirmation?
    @Published var coordinator: ThreadMcpAppWebCoordinator?
    private var confirmContinuation: CheckedContinuation<Bool, Never>?
    /// The button the person pressed; the app hears it once the sheet has finished going away.
    private var confirmChoice: Bool?
    private var confirmationID: UUID?
    private var host: ThreadMcpAppHost?
    private(set) var generation = 0
    private var crashState = ThreadMcpAppViewState()
    private var receivedResult = false
    private var toolCallGeneration = 0
    private let client: any GoatCoreMcpAppClient
    private let viewModel: ThreadDetailViewModel
    private let environmentID: String?
    private let slotID: String
    private(set) var reference: GoatMcpAppReference
    private let openURL: @MainActor (URL) async -> Bool
    private let share: @MainActor (Data, String, String?) async throws -> Bool
    private let loadTimeout: Duration
    private(set) var context: [String: Any] = [:]
    var confirmationPresenter: (any ThreadMcpAppConfirmationPresenter)?
    /// Where this copy of the app is drawn, and how it changes places (ThreadMcpAppRuntime+DisplayMode.swift).
    var displayMode = ThreadMcpAppDisplayMode.inline
    var screen: ThreadMcpAppScreen?
    /// The app is on the full-screen route, so the copy in the feed holds no document.
    @Published var isShownFullscreen = false
    private(set) var isUserActive = false
    /// The copy on the full-screen route, which the feed lets finish before it loads its own.
    static weak var fullscreenCopy: ThreadMcpAppRuntime?

    init(client: any GoatCoreMcpAppClient, viewModel: ThreadDetailViewModel, environmentID: String?,
         reference: GoatMcpAppReference, slotID: String, openURL: @escaping @MainActor (URL) async -> Bool,
         share: (@MainActor (Data, String, String?) async throws -> Bool)? = nil, loadTimeout: Duration = .seconds(20),
         confirmationPresenter: (any ThreadMcpAppConfirmationPresenter)? = nil) {
        self.client = client; self.viewModel = viewModel; self.environmentID = environmentID
        self.reference = reference; self.slotID = slotID; self.openURL = openURL
        self.share = share ?? { bytes, name, mimeType in
            let file = try ThreadMediaShare.generatedFile(data: bytes, name: name, mimeType: mimeType)
            return try await ThreadMediaSharePresenter.shareOutcome(file).downloadShared()
        }
        self.loadTimeout = loadTimeout
        self.confirmationPresenter = confirmationPresenter
        self.height = LiveHtmlWebViewPoolCoordinator.shared.cachedHeight(for: slotID) ?? 420
    }

    func start() async {
        guard !isShownFullscreen else { return }
        if displayMode == .fullscreen { Self.fullscreenCopy = self }
        generation += 1
        let current = generation
        host?.dispose(); host = nil; coordinator = nil; status = .loading; loaded = false; receivedResult = false
        decline()
        do {
            let asset = try await client.mcpAppAssetURL(threadID: reference.sourceThreadID, environmentID: environmentID, attachmentID: reference.attachmentID)
            guard current == generation else { return }
            // Only the demo client may hand over an inline document; a live asset must be plain http(s) (independent review P2-1).
            let allowsInlineDocument = client is PreviewGoatCoreClient
            guard ThreadMcpAppDocument.acceptsAsset(asset.url, allowsInlineDocument: allowsInlineDocument) else {
                failLoad()
                return
            }
            let secret = LiveHtmlSecurityPolicy.generateBridgeSecret()
            let target = GoatMcpAppTarget(threadID: reference.sourceThreadID, itemID: reference.itemID, environmentID: environmentID)
            let bridge = ThreadMcpAppBridge(client: client, target: target, server: reference.server, conversationID: viewModel.threadID,
                binding: { [weak self] in
                    guard let self, self.generation == current else { return nil }
                    return self.viewModel.loadTaskKey + ":\(current)"
                },
                confirm: { [weak self] request in await self?.ask(request) ?? false },
                send: { [weak self, weak viewModel] text in
                    guard let viewModel else { throw ThreadMcpAppHostRefusal(message: "The conversation changed. Try again.") }
                    try await viewModel.queueMcpAppMessage(text, in: self?.displayMode == .fullscreen ? viewModel.aiDataAppScope : nil)
                }, open: openURL, share: share)
            // Posts and size changes belong to this document only (independent review P2-2).
            let options = bridge.options(sandbox: sandbox(), post: { [weak self] data in
                    guard let self, self.generation == current else { return }
                    self.coordinator?.post(data)
                },
                context: { [weak self] in self?.context ?? [:] }, sizeChanged: { [weak self] _, value in
                    guard let self, self.generation == current, self.displayMode == .inline,
                          let value, let value = ThreadMcpAppViewState.height(value) else { return }
                    let height = CGFloat(value)
                    self.height = height; LiveHtmlWebViewPoolCoordinator.shared.recordHeight(height, for: self.slotID)
                }, isUserActive: { [weak self] in self?.isUserActive ?? false },
                requestDisplayMode: { [weak self] mode in await self?.changeDisplayMode(to: mode, generation: current) ?? .inline },
                teardown: { [weak self] in Task { await self?.requestedTeardown(generation: current) } })
            let host = ThreadMcpAppHost(options: options)
            self.host = host
            // Every callback belongs to this document; a replaced web view's late callbacks are dropped (RN guards the current
            // host, `McpAppWebView.tsx:533-540`).
            let frameURL = ThreadMcpAppDocument.frameURL(asset.url, dark: context["theme"] as? String == "dark")
            coordinator = ThreadMcpAppWebCoordinator(asset: frameURL, secret: secret, generation: current, permissions: reference.permissions,
                allowsInlineDocument: allowsInlineDocument,
                onMessage: { [weak self] data, isUserActive in
                    guard let self, self.generation == current else { return }
                    self.isUserActive = isUserActive
                    self.host?.receive(data)
                    self.isUserActive = false
                },
                onNavigated: { [weak self] in
                    guard let self, self.generation == current else { return }
                    self.navigateAway()
                },
                onTerminated: { [weak self] in
                    guard let self, self.generation == current else { return }
                    if self.crashState.processTerminated() {
                        Task { [weak self] in
                            guard let self, self.generation == current else { return }
                            await self.start()
                        }
                    }
                    else { self.failLoad() }
                },
                onLoaded: { [weak self] in
                    guard let self, self.generation == current else { return }
                    self.loaded = true
                },
                onFailed: { [weak self] in
                    guard let self, self.generation == current else { return }
                    self.failLoad()
                },
                onRejected: { [weak self] id, rejection in
                    guard let self, self.generation == current else { return }
                    self.host?.reject(id, rejection)
                })
            status = .ready
            watchLoad(generation: current)
            await refreshToolCall()
            if let info = try? await client.mcpAppRequest(target, .toolInfo(name: reference.tool)),
               let obj = try? JSONSerialization.jsonObject(with: info) as? [String: Any], let tool = obj["tool"], current == generation {
                context["toolInfo"] = ["tool": tool]
                host.updateHostContext()
            }
        } catch {
            guard current == generation else { return }
            failLoad()
        }
    }

    /// RN shows "Unable to load the <server> app" for a WebView or HTTP error (`McpAppWebView.tsx:756-757,765-768`); native adds Reload.
    private func failLoad() {
        stop(sendTeardown: false)
        status = .failed("Unable to load the \(reference.server) app")
    }

    /// WebKit reports no failure for a subframe that cannot connect, so an app that has not started (`ui/initialize`) by the
    /// timeout counts as a failed load.
    private func watchLoad(generation current: Int) {
        let timeout = loadTimeout
        Task { [weak self] in
            try? await Task.sleep(for: timeout)
            self?.loadDeadlinePassed(generation: current)
        }
    }

    /// The load deadline for one document: if it is still the current one and the app has not initialized, the load failed.
    func loadDeadlinePassed(generation current: Int) {
        guard generation == current, status == .ready, host?.initialized != true else { return }
        failLoad()
    }

    func refresh(reference: GoatMcpAppReference) async {
        let changed = self.reference.itemRevision != reference.itemRevision
        self.reference = reference
        if changed || (reference.itemRevision == nil && !receivedResult) { await refreshToolCall() }
    }

    private func refreshToolCall() async {
        let current = generation
        toolCallGeneration += 1
        let requestGeneration = toolCallGeneration
        do {
            let call = try await client.mcpAppToolCall(threadID: reference.sourceThreadID, environmentID: environmentID,
                                                       itemID: reference.itemID, runID: reference.runID)
            guard current == generation, requestGeneration == toolCallGeneration else { return }
            let arguments = call.arguments.flatMap { try? JSONSerialization.jsonObject(with: $0, options: .fragmentsAllowed) }
            let result = call.result.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
            guard let host else { return }
            // Counted only when a host took it; `start()` reads the call again for the host it makes (independent review P2-7).
            if result != nil { receivedResult = true }
            host.setToolCall(arguments: arguments, result: result)
        } catch { /* Producing output may be unavailable while the app is already usable. */ }
    }

    func updateContext(palette: GoatColorPalette, dark: Bool, width: CGFloat, height: CGFloat = 0) {
        var next: [String: Any] = [
            "theme": dark ? "dark" : "light", "displayMode": displayMode.rawValue,
            "availableDisplayModes": screen == nil ? ["inline"] : ["inline", "fullscreen"],
            "userAgent": "goat2/\(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0")",
            "styles": ["variables": ["--color-background-primary": palette.screen.hexString,
                                     "--color-background-secondary": palette.card.hexString,
                                     "--color-background-tertiary": palette.groupedCard.hexString,
                                     "--color-background-inverse": palette.foreground.hexString,
                                     "--color-background-danger": palette.diffRemoveSurface.hexString,
                                     "--color-background-info": palette.focus.hexString,
                                     "--color-background-warning": palette.warning.hexString,
                                     "--font-sans": "-apple-system, sans-serif",
                                     "--font-mono": "ui-monospace, monospace",
                                     "--border-radius-md": "\(Int(GoatTokens.Radius.card))px",
                                     "--color-text-primary": palette.foreground.hexString,
                                     "--color-text-secondary": palette.foregroundMuted.hexString,
                                     "--color-text-tertiary": palette.foregroundMuted.hexString,
                                     "--color-text-inverse": palette.screen.hexString,
                                     "--color-text-info": palette.focus.hexString,
                                     "--color-text-danger": palette.danger.hexString,
                                     "--color-text-success": palette.statusOnline.hexString,
                                     "--color-text-warning": palette.warning.hexString,
                                     "--color-border-primary": palette.border.hexString,
                                     "--color-border-secondary": palette.border.hexString,
                                     "--color-border-danger": palette.danger.hexString,
                                     "--color-ring-primary": palette.focus.hexString]],
            "containerDimensions": displayMode == .fullscreen
                ? ["width": Double(width), "height": Double(height)] : ["width": Double(width), "maxHeight": 420],
            "platform": "mobile",
            "locale": Locale.current.identifier, "timeZone": TimeZone.current.identifier,
            "deviceCapabilities": ["touch": true, "hover": false],
            "safeAreaInsets": ["top": 0, "right": 0, "bottom": 0, "left": 0],
        ]
        if let info = context["toolInfo"] { next["toolInfo"] = info }
        context = next; host?.updateHostContext()
    }

    private func sandbox() -> [String: Any] {
        var result: [String: Any] = [:]
        if let csp = reference.csp {
            var value: [String: Any] = [:]
            value["connectDomains"] = csp.connectDomains; value["resourceDomains"] = csp.resourceDomains
            value["frameDomains"] = csp.frameDomains; value["baseUriDomains"] = csp.baseUriDomains
            result["csp"] = value
        }
        if let permissions = reference.permissions {
            var value: [String: Any] = [:]
            if permissions.camera { value["camera"] = [:] as [String: Any] }
            if permissions.microphone { value["microphone"] = [:] as [String: Any] }
            if permissions.clipboardWrite { value["clipboardWrite"] = [:] as [String: Any] }
            result["permissions"] = value
        }
        return result
    }

    func ask(_ request: ThreadMcpAppConfirmation) async -> Bool {
        guard confirmContinuation == nil else { return false }
        return await withCheckedContinuation { continuation in
            confirmContinuation = continuation; confirmChoice = nil
            let id = request.id; confirmationID = id
            if let confirmationPresenter {
                let presented = confirmationPresenter.present(request) { [weak self] answer in
                    guard let self, self.confirmationID == id else { return }
                    self.finishConfirmation(answer)
                }
                if !presented { finishConfirmation(false) }
            } else {
                #if canImport(UIKit)
                finishConfirmation(false)
                #else
                confirmation = request
                #endif
            }
        }
    }
    /// A button in the sheet: records the choice and dismisses the sheet. The app hears the answer from `sheetDismissed()`,
    /// so what it does next (the share sheet for a download) never presents over the closing sheet (independent review P1-2).
    func answer(_ accepted: Bool) {
        guard confirmContinuation != nil else { return }
        confirmChoice = accepted
        confirmation = nil
    }
    /// The sheet's `onDismiss`: it has gone, by a button or a swipe (a swipe declines).
    func sheetDismissed() { finishConfirmation(confirmChoice ?? false) }
    /// The document went away; nothing is on screen to wait for.
    func decline() {
        guard let id = confirmationID else { return }
        // Invalidate first. Dismissal can synchronously deliver an old button callback.
        finishConfirmation(false)
        confirmationPresenter?.dismiss(id: id)
    }
    private func finishConfirmation(_ accepted: Bool) {
        let continuation = confirmContinuation
        confirmContinuation = nil; confirmChoice = nil; confirmation = nil; confirmationID = nil
        continuation?.resume(returning: accepted)
    }
    func reload() async {
        crashState = ThreadMcpAppViewState(); height = 420
        LiveHtmlWebViewPoolCoordinator.shared.recordHeight(height, for: slotID)
        await start()
    }
    /// The app asked to go away; only the document that asked is torn down.
    func requestedTeardown(generation requested: Int) async {
        guard await wrapUp(generation: requested) else { return }
        stop(sendTeardown: false)
        if displayMode == .fullscreen { screen?.close() } else { status = .closed }
    }
    /// Lets the document save its work before it goes. False when another document has taken its place by then.
    func wrapUp(generation requested: Int) async -> Bool {
        guard generation == requested, let host else { return false }
        await host.teardown()
        return generation == requested
    }
    private func navigateAway() { stop(sendTeardown: false); status = .navigated }
    func stop(sendTeardown: Bool = true) {
        generation += 1; decline()
        if sendTeardown { host?.teardownWithoutWaiting() } else { host?.dispose() }
        // Never `.ready` without a document: a stopped view shows the loading state until it starts again (independent review P2-3).
        host = nil; coordinator = nil; loaded = false; status = .loading
    }
}
#endif
