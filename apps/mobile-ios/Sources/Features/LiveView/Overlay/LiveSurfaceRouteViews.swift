import SwiftUI

/// RN remote-machine thread ids carry this prefix (REMOTE_MACHINE_ID_PREFIX; native ArtifactsModels.swift:10).
enum LiveSurfaceThreadIds {
    static let remoteMachinePrefix = "goat2-remote:"

    static func isRemoteMachineThread(_ threadId: String) -> Bool {
        if threadId.hasPrefix(remoteMachinePrefix) { return true }
        if let parsed = HostScopedThreadID.parse(threadId) {
            return parsed.threadID.hasPrefix(remoteMachinePrefix)
        }
        return false
    }

    /// Parses `goat2-remote:<nodeId>:<rawThreadId>` (including inside a `host:<env>::...` wrapper).
    static func parseRemoteMachineThread(_ threadId: String) -> (nodeId: String, rawThreadId: String)? {
        let candidate: String
        if let parsed = HostScopedThreadID.parse(threadId) {
            candidate = parsed.threadID
        } else {
            candidate = threadId
        }
        guard candidate.hasPrefix(remoteMachinePrefix) else { return nil }
        let remainder = candidate.dropFirst(remoteMachinePrefix.count)
        guard let colon = remainder.firstIndex(of: ":") else { return nil }
        let nodeId = String(remainder[..<colon]).trimmingCharacters(in: .whitespacesAndNewlines)
        let rawThreadId = String(remainder[remainder.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !nodeId.isEmpty, !rawThreadId.isEmpty else { return nil }
        return (nodeId, rawThreadId)
    }
}

/// The ThreadDevicePreview route screen. Holds its view model for the life of the presented layer, so navigator
/// A route screen that claims its launch focus when SwiftUI first evaluates it as a presented layer. Building the
/// route view (navigator canDraw probes, rebuilds of lower layers) never claims anything. Presented layers nest, so
/// first evaluation follows presentation order and each layer takes its own launch.
struct LivePreviewFocusedRoute<Content: View>: View {
    @State private var claim = LivePreviewFocusClaim()
    let take: @MainActor () -> LivePreviewFocus?
    @ViewBuilder let content: (LivePreviewFocus?) -> Content

    var body: some View {
        content(claim.resolve(take))
    }
}

/// The ThreadDevicePreview route screen. Holds its view model for the life of the presented layer, so navigator
/// updates never restart the stream. No header and no swipe dismissal (Stack.tsx:905-914).
struct LiveDevicePreviewRoute: View {
    @State private var model: DevicePreviewViewModel
    let onClose: () -> Void

    init(ref: GoatThreadRef, client: any DevicePreviewClientProtocol, focus: LivePreviewFocus?, onClose: @escaping () -> Void) {
        var deviceKey: String?
        if case .device(let key)? = focus { deviceKey = key }
        let scopedClient = (client as? any EnvironmentScopingDevicePreviewClient)?.scoped(to: ref.environmentId) ?? client
        _model = State(initialValue: DevicePreviewViewModel(
            threadId: ref.threadId,
            isRemoteThread: LiveSurfaceThreadIds.isRemoteMachineThread(ref.threadId),
            client: scopedClient,
            initialDeviceKey: deviceKey
        ))
        self.onClose = onClose
    }

    var body: some View {
        DevicePreviewScreenView(viewModel: model, onClose: onClose)
            .liveSurfaceFullScreenChrome()
    }
}

/// The ThreadBrowserPreview route screen (Stack.tsx:916-923).
struct LiveBrowserPreviewRoute: View {
    @State private var model: RemoteBrowserViewModel
    @State private var handoff: RemoteBrowserHandoff?
    let onClose: () -> Void

    init(ref: GoatThreadRef, service: any RemoteBrowserServiceProtocol, focus: LivePreviewFocus?, onClose: @escaping () -> Void) {
        var tabId: String?
        var surface = RemoteBrowserSurface.browser
        var page: String?
        if case .page(let url)? = focus { page = url }
        if case .step(let step)? = focus {
            tabId = step.tabID
            _handoff = State(initialValue: step)
        }
        if case .browser(let tab, let chosen)? = focus {
            tabId = tab
            surface = chosen
        }
        let scopedService = (service as? any EnvironmentScopingRemoteBrowserService)?.scoped(to: ref.environmentId) ?? service
        let model = RemoteBrowserViewModel(
            service: scopedService, threadId: ref.threadId, surface: surface, initialTabId: tabId, initialPage: page
        )
        // The list of tabs can be older than the step. Its tab stays until the list names it.
        if case .step? = focus { model.openedTabId = tabId }
        _model = State(initialValue: model)
        self.onClose = onClose
    }

    var body: some View {
        RemoteBrowserScreenView(viewModel: model, onClose: onClose, handoff: handoff)
            .liveSurfaceFullScreenChrome()
    }
}

/// The device preview embedded in a wide thread's inspector (thread-inspector-preview.tsx:59-81): Close, the name and
/// Maximize device; Maximize opens the full-screen route on the selected device.
public struct LiveDeviceInspectorView: View {
    @State private var model: DevicePreviewViewModel
    private let onClose: () -> Void
    private let onMaximize: (String?) -> Void

    public init(
        ref: GoatThreadRef, client: any DevicePreviewClientProtocol, initialDeviceKey: String? = nil,
        onClose: @escaping () -> Void, onMaximize: @escaping (String?) -> Void
    ) {
        let scopedClient = (client as? any EnvironmentScopingDevicePreviewClient)?.scoped(to: ref.environmentId) ?? client
        _model = State(initialValue: DevicePreviewViewModel(
            threadId: ref.threadId,
            isRemoteThread: LiveSurfaceThreadIds.isRemoteMachineThread(ref.threadId),
            client: scopedClient,
            initialDeviceKey: initialDeviceKey
        ))
        self.onClose = onClose
        self.onMaximize = onMaximize
    }

    public var body: some View {
        DevicePreviewScreenView(viewModel: model, onClose: onClose, onMaximize: onMaximize)
    }
}

extension View {
    /// RN headerShown false and gestureEnabled false on the full-screen modal routes (Stack.tsx:905-923).
    func liveSurfaceFullScreenChrome() -> some View {
        #if os(iOS)
        self.toolbar(.hidden, for: .navigationBar).interactiveDismissDisabled()
        #else
        self.interactiveDismissDisabled()
        #endif
    }
}
