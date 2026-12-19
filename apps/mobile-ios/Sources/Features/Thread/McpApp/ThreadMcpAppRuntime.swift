#if canImport(WebKit)
import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

@MainActor
protocol ThreadMcpAppConfirmationPresenter {
    func present(_ request: ThreadMcpAppConfirmation, completion: @escaping @MainActor (Bool) -> Void) -> Bool
    func dismiss()
}

#if canImport(UIKit)
@MainActor
final class ThreadMcpAppAlertPresenter: ThreadMcpAppConfirmationPresenter {
    private weak var alert: UIAlertController?

    func present(_ request: ThreadMcpAppConfirmation, completion: @escaping @MainActor (Bool) -> Void) -> Bool {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard let root = scenes.first(where: { $0.activationState == .foregroundActive })?.windows.first(where: \.isKeyWindow)?.rootViewController else { return false }
        var presenter = root
        while let next = presenter.presentedViewController { presenter = next }
        let alert = UIAlertController(title: request.title, message: request.detail, preferredStyle: .alert)
        func action(_ title: String, style: UIAlertAction.Style, accepted: Bool) -> UIAlertAction {
            UIAlertAction(title: title, style: style) { [weak alert] _ in
                guard let alert else { completion(false); return }
                alert.dismiss(animated: true) { completion(accepted) }
            }
        }
        alert.addAction(action("Cancel", style: .cancel, accepted: false))
        alert.addAction(action(request.action, style: .default, accepted: true))
        self.alert = alert
        presenter.present(alert, animated: true)
        return true
    }

    func dismiss() { alert?.dismiss(animated: true); alert = nil }
}
#endif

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
    private var reference: GoatMcpAppReference
    private let openURL: @MainActor (URL) async -> Bool
    private let share: @MainActor (Data, String, String?) async throws -> Bool
    private let loadTimeout: Duration
    private var context: [String: Any] = [:]
    private let confirmationPresenter: (any ThreadMcpAppConfirmationPresenter)?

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
        #if canImport(UIKit)
        self.confirmationPresenter = confirmationPresenter ?? ThreadMcpAppAlertPresenter()
        #else
        self.confirmationPresenter = confirmationPresenter
        #endif
        self.height = LiveHtmlWebViewPoolCoordinator.shared.cachedHeight(for: slotID) ?? 420
    }

    func start() async {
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
                send: { [weak viewModel] text in
                    guard let viewModel else { throw ThreadMcpAppHostRefusal(message: "The conversation changed. Try again.") }
                    try await viewModel.queueMcpAppMessage(text)
                }, open: openURL, share: share)
            // Posts and size changes belong to this document only (independent review P2-2).
            let options = bridge.options(sandbox: sandbox(), post: { [weak self] data in
                    guard let self, self.generation == current else { return }
                    self.coordinator?.post(data)
                },
                context: { [weak self] in self?.context ?? [:] }, sizeChanged: { [weak self] _, value in
                    guard let self, self.generation == current, let value, let value = ThreadMcpAppViewState.height(value) else { return }
                    let height = CGFloat(value)
                    self.height = height; LiveHtmlWebViewPoolCoordinator.shared.recordHeight(height, for: self.slotID)
                }, teardown: { [weak self] in Task { await self?.requestedTeardown(generation: current) } })
            let host = ThreadMcpAppHost(options: options)
            self.host = host
            // Every callback belongs to this document; a replaced web view's late callbacks are dropped (RN guards the current
            // host, `McpAppWebView.tsx:533-540`).
            let frameURL = ThreadMcpAppDocument.frameURL(asset.url, dark: context["theme"] as? String == "dark")
            coordinator = ThreadMcpAppWebCoordinator(asset: frameURL, secret: secret, generation: current, permissions: reference.permissions,
                allowsInlineDocument: allowsInlineDocument,
                onMessage: { [weak self] data, _ in
                    guard let self, self.generation == current else { return }
                    self.host?.receive(data)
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

    func updateContext(palette: GoatColorPalette, dark: Bool, width: CGFloat) {
        var next: [String: Any] = [
            "theme": dark ? "dark" : "light", "displayMode": "inline", "availableDisplayModes": ["inline"],
            "userAgent": "t3-code/\(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0")",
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
            "containerDimensions": ["width": Double(width), "maxHeight": 420], "platform": "mobile",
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
            let id = UUID(); confirmationID = id
            if let confirmationPresenter {
                let presented = confirmationPresenter.present(request) { [weak self] answer in
                    guard let self, self.confirmationID == id else { return }
                    self.finishConfirmation(answer)
                }
                if !presented { finishConfirmation(false) }
            } else { confirmation = request }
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
    func decline() { confirmationPresenter?.dismiss(); finishConfirmation(false) }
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
        guard generation == requested, let currentHost = host else { return }
        let current = generation
        await currentHost.teardown()
        guard generation == current else { return }
        stop(sendTeardown: false); status = .closed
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
