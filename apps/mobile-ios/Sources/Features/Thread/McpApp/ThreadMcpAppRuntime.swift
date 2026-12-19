#if canImport(WebKit)
import Foundation
import SwiftUI

@MainActor
final class ThreadMcpAppRuntime: ObservableObject {
    enum Status: Equatable { case loading, ready, navigated, failed(String) }
    @Published var status: Status = .loading
    @Published var height: CGFloat
    @Published var confirmation: ThreadMcpAppConfirmation?
    @Published var coordinator: ThreadMcpAppWebCoordinator?
    private var confirmContinuation: CheckedContinuation<Bool, Never>?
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
    private var context: [String: Any] = [:]

    init(client: any GoatCoreMcpAppClient, viewModel: ThreadDetailViewModel, environmentID: String?,
         reference: GoatMcpAppReference, slotID: String, openURL: @escaping @MainActor (URL) async -> Bool) {
        self.client = client; self.viewModel = viewModel; self.environmentID = environmentID
        self.reference = reference; self.slotID = slotID; self.openURL = openURL
        self.height = LiveHtmlWebViewPoolCoordinator.shared.cachedHeight(for: slotID) ?? 320
    }

    func start() async {
        generation += 1
        let current = generation
        host?.dispose(); host = nil; coordinator = nil; status = .loading; receivedResult = false
        decline()
        do {
            let asset = try await client.mcpAppAssetURL(threadID: reference.sourceThreadID, environmentID: environmentID, attachmentID: reference.attachmentID)
            guard current == generation else { return }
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
                }, open: openURL, share: { bytes, name in
                    let file = try ThreadMediaShare.generatedFile(data: bytes, name: name)
                    return await ThreadMediaSharePresenter.shareResult(file)
                })
            let options = bridge.options(sandbox: sandbox(), post: { [weak self] in self?.coordinator?.post($0) },
                context: { [weak self] in self?.context ?? [:] }, sizeChanged: { [weak self] _, value in
                    guard let self, let value else { return }
                    let height = CGFloat(ThreadMcpAppViewState.height(value))
                    self.height = height; LiveHtmlWebViewPoolCoordinator.shared.recordHeight(height, for: self.slotID)
                }, teardown: { [weak self] in Task { await self?.requestedTeardown(generation: current) } })
            let host = ThreadMcpAppHost(options: options)
            self.host = host
            // Every callback belongs to this document; a replaced web view's late callbacks are dropped (RN guards the current
            // host, `McpAppWebView.tsx:533-540`).
            coordinator = ThreadMcpAppWebCoordinator(asset: asset.url, secret: secret, generation: current,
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
                    else { self.stop(sendTeardown: false); self.status = .failed("The app stopped unexpectedly.") }
                })
            status = .ready
            await refreshToolCall()
            if let info = try? await client.mcpAppRequest(target, .toolInfo(name: reference.tool)),
               let obj = try? JSONSerialization.jsonObject(with: info) as? [String: Any], let tool = obj["tool"], current == generation {
                context["toolInfo"] = ["tool": tool]
                host.updateHostContext()
            }
        } catch {
            guard current == generation else { return }
            status = .failed(error.localizedDescription)
        }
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
            if result != nil { receivedResult = true }
            host?.setToolCall(arguments: arguments, result: result)
        } catch { /* Producing output may be unavailable while the app is already usable. */ }
    }

    func updateContext(palette: GoatColorPalette, dark: Bool, width: CGFloat) {
        var next: [String: Any] = [
            "theme": dark ? "dark" : "light", "displayMode": "inline", "availableDisplayModes": ["inline"],
            "styles": ["variables": ["--color-background-primary": palette.screen.hexString,
                                     "--color-background-secondary": palette.card.hexString,
                                     "--color-background-tertiary": palette.groupedCard.hexString,
                                     "--color-background-inverse": palette.foreground.hexString,
                                     "--color-background-danger": palette.diffRemoveSurface.hexString,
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
            if permissions.geolocation { value["geolocation"] = [:] as [String: Any] }
            if permissions.clipboardWrite { value["clipboardWrite"] = [:] as [String: Any] }
            result["permissions"] = value
        }
        return result
    }

    private func ask(_ request: ThreadMcpAppConfirmation) async -> Bool {
        guard confirmContinuation == nil else { return false }
        return await withCheckedContinuation { continuation in
            confirmContinuation = continuation; confirmation = request
        }
    }
    func answer(_ accepted: Bool) {
        let continuation = confirmContinuation; confirmContinuation = nil; confirmation = nil
        continuation?.resume(returning: accepted)
    }
    func decline() { answer(false) }
    func reload() async { crashState = ThreadMcpAppViewState(); await start() }
    /// The app asked to go away; only the document that asked is torn down.
    func requestedTeardown(generation requested: Int) async {
        guard generation == requested, let currentHost = host else { return }
        let current = generation
        await currentHost.teardown()
        guard generation == current else { return }
        navigateAway()
    }
    private func navigateAway() { stop(sendTeardown: false); status = .navigated }
    func stop(sendTeardown: Bool = true) {
        generation += 1; decline()
        if sendTeardown { host?.teardownWithoutWaiting() } else { host?.dispose() }
        host = nil; coordinator = nil
    }
}
#endif
