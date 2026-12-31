import SwiftUI

// Wiring of the two live surfaces (pass-3 P3C-01, P3C-10). RN opens them as full-screen modals with no header and
// swipe dismissal off (apps/mobile/src/Stack.tsx:905-923) from the thread's floating control
// (ThreadDetailScreen.tsx:333-361), the wide thread's inspector (thread-inspector-preview.tsx:59-81) and running
// work-log cells (thread-work-log.tsx:1114-1143).

/// The host clients behind the two surfaces. The core bridge lane fills current for real builds; until it does, no
/// client exists, the routes are not registered, and their entry points stay hidden (GoatNavigator.canOpen).
public struct LiveSurfaceClients: Sendable {
    public var device: (any DevicePreviewClientProtocol)?
    public var browser: (any RemoteBrowserServiceProtocol)?

    public init(device: (any DevicePreviewClientProtocol)? = nil, browser: (any RemoteBrowserServiceProtocol)? = nil) {
        self.device = device
        self.browser = browser
    }

    /// The clients this build has when no explicit `GoatCoreClientProtocol` is supplied.
    @MainActor public static var current: LiveSurfaceClients {
        #if DEBUG
        if GoatPreviewDemoLaunch.isRequested() { return previewDemo }
        #endif
        return LiveSurfaceClients()
    }

    /// Resolves live preview clients for `client` without synchronously touching SQLite/Keychain
    /// pre-cutover. Preview-demo builds continue to use the deterministic demo fixtures.
    @MainActor public static func resolve(for client: any GoatCoreClientProtocol) -> LiveSurfaceClients {
        #if DEBUG
        if GoatPreviewDemoLaunch.isRequested() { return previewDemo }
        #endif
        if let provider = client as? any GoatCoreLivePreviewProviding {
            return provider.makeLiveSurfaceClients()
        }
        return LiveSurfaceClients()
    }

    /// Returns a view of these clients pinned to `environmentID` for strict multi-host isolation.
    public func scoped(to environmentID: String) -> LiveSurfaceClients {
        let trimmed = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return self }
        let scopedDevice = (device as? any EnvironmentScopingDevicePreviewClient)?.scoped(to: trimmed) ?? device
        let scopedBrowser = (browser as? any EnvironmentScopingRemoteBrowserService)?.scoped(to: trimmed) ?? browser
        return LiveSurfaceClients(device: scopedDevice, browser: scopedBrowser)
    }

    #if DEBUG
    /// The preview-demo clients, made once.
    @MainActor static let previewDemo = LiveSurfaceClients(
        device: PreviewDevicePreviewClient(followsRequestedThread: true, demoStreams: true),
        // Without a browser the floating cards do not cover the top of the thread.
        browser: ProcessInfo.processInfo.arguments.contains("-goat-preview-no-browser") ? nil : PreviewRemoteBrowserService()
    )
    #endif
}

/// What a launch asks the opened screen to show first. Deep links carry none and get the default.
public enum LivePreviewFocus: Sendable, Hashable {
    /// RN deviceKey (thread-inspector-preview.tsx:62-66): the inspector's selected device on Maximize.
    case device(key: String?)
    /// RN tabId and surface (ThreadDetailScreen.tsx:355-361, thread-work-log.tsx:1114-1140, ThreadBrowserFloat.tsx:117-118,
    /// BrowserPreviewRouteScreen.tsx:75-87): a running desktop or window cell opens the desktop surface.
    case browser(tabId: String?, surface: RemoteBrowserSurface)
    /// An address to open in a new tab on the thread's computer, such as a localhost link from its terminal.
    case page(url: String)
    /// A step in the agent's tab that only a person can do.
    case step(RemoteBrowserHandoff)
}

/// Launch focus bound to the presented layer the navigator created for it, consumed once by that layer's screen
/// in presentation order, and dropped when the layer is dismissed. A refused navigation records nothing.
@MainActor
public final class LivePreviewLaunchRequests {
    private var focusByLayer: [UUID: LivePreviewFocus] = [:]
    private var consumedLayers: Set<UUID> = []

    public init() {}

    func record(_ focus: LivePreviewFocus, layer: UUID) {
        focusByLayer[layer] = focus
    }

    /// The focus for the first not-yet-built layer showing this route, or nil (default focus).
    func take(for route: GoatRoute, in navigator: GoatNavigator) -> LivePreviewFocus? {
        prune(navigator)
        guard let layer = navigator.presentations.first(where: { $0.root == route && !consumedLayers.contains($0.id) })
        else { return nil }
        consumedLayers.insert(layer.id)
        return focusByLayer.removeValue(forKey: layer.id)
    }

    var pendingCount: Int { focusByLayer.count }

    private func prune(_ navigator: GoatNavigator) {
        let live = Set(navigator.presentations.map(\.id))
        focusByLayer = focusByLayer.filter { live.contains($0.key) }
        consumedLayers.formIntersection(live)
    }
}

/// A presented screen's one claim on its launch focus. The screen holds it in @State, so it survives rebuilds of
/// the route view: the first body evaluation of the presented layer takes the focus and every later one reuses it.
@MainActor
final class LivePreviewFocusClaim {
    private var isResolved = false
    private var focus: LivePreviewFocus?

    func resolve(_ take: () -> LivePreviewFocus?) -> LivePreviewFocus? {
        if !isResolved {
            focus = take()
            isResolved = true
        }
        return focus
    }
}

public enum LiveSurfaceDestinations {
    @MainActor private static var requestsByNavigator: [ObjectIdentifier: LivePreviewLaunchRequests] = [:]

    /// One launch-request store per navigator.
    @MainActor public static func requests(for navigator: GoatNavigator) -> LivePreviewLaunchRequests {
        let key = ObjectIdentifier(navigator)
        if let existing = requestsByNavigator[key] { return existing }
        let created = LivePreviewLaunchRequests()
        requestsByNavigator[key] = created
        return created
    }

    /// Registers each surface whose client exists. The App layer calls this once:
    /// LiveSurfaceDestinations.register(into: registry, navigator: workspace.navigator, clients: .current)
    @MainActor
    public static func register(into registry: GoatDestinationRegistry, navigator: GoatNavigator, clients: LiveSurfaceClients) {
        let requests = requests(for: navigator)
        if let device = clients.device {
            registry.register(.threadDevicePreview) { [weak navigator] route in
                if let navigator, case .threadDevicePreview(let ref) = route {
                    LivePreviewFocusedRoute(take: { requests.take(for: route, in: navigator) }) { focus in
                        LiveDevicePreviewRoute(
                            ref: ref, client: device, focus: focus, onClose: { navigator.dismissPresentation() }
                        )
                    }
                }
            }
        }
        if let browser = clients.browser {
            registry.register(.threadBrowserPreview) { [weak navigator] route in
                if let navigator, case .threadBrowserPreview(let ref) = route {
                    LivePreviewFocusedRoute(take: { requests.take(for: route, in: navigator) }) { focus in
                        LiveBrowserPreviewRoute(
                            ref: ref, service: browser, focus: focus, onClose: { navigator.dismissPresentation() }
                        )
                    }
                }
            }
        }
    }
}

/// The closures the thread's entry points call. Thread chrome (S6) passes openDevicePreview and openBrowserPreview
/// to the floating control (12B FloatingControlActions); the work log calls openLiveView; the inspector calls
/// maximizeDevice.
@MainActor
public struct LiveSurfaceActions {
    public let thread: GoatThreadRef
    private let navigator: GoatNavigator
    private let requests: LivePreviewLaunchRequests
    private let isWideLayout: @MainActor () -> Bool
    private let openDeviceInspector: (@MainActor () -> Void)?

    /// openDeviceInspector: on a wide thread RN shows the device in the inspector instead of the full-screen
    /// route (ThreadDetailScreen.tsx:333-345); the thread chrome supplies it with isWideLayout.
    public init(
        thread: GoatThreadRef, navigator: GoatNavigator,
        isWideLayout: @escaping @MainActor () -> Bool = { false },
        openDeviceInspector: (@MainActor () -> Void)? = nil
    ) {
        self.thread = thread
        self.navigator = navigator
        self.requests = LiveSurfaceDestinations.requests(for: navigator)
        self.isWideLayout = isWideLayout
        self.openDeviceInspector = openDeviceInspector
    }

    /// Whether each entry point may show (its screen is registered).
    public var canOpenDevicePreview: Bool { navigator.canOpen(.threadDevicePreview) }
    public var canOpenBrowserPreview: Bool { navigator.canOpen(.threadBrowserPreview) }

    /// "View device(s)" on the floating control.
    @discardableResult
    public func openDevicePreview() -> Bool {
        if isWideLayout(), let openDeviceInspector {
            openDeviceInspector()
            return true
        }
        return open(.threadDevicePreview(thread), focus: .device(key: nil))
    }

    /// "View browser" on the floating control.
    @discardableResult
    public func openBrowserPreview() -> Bool {
        open(.threadBrowserPreview(thread), focus: .browser(tabId: nil, surface: .browser))
    }

    /// Opens an address in a browser tab on the thread's computer and shows it.
    @discardableResult
    public func openPage(_ url: String) -> Bool {
        open(.threadBrowserPreview(thread), focus: .page(url: url))
    }

    /// Opens the agent's tab for a step, with a button there that tells the agent to go on.
    @discardableResult
    func openStep(_ handoff: RemoteBrowserHandoff) -> Bool {
        open(.threadBrowserPreview(thread), focus: .step(handoff))
    }

    /// Maximize device in the inspector: the full-screen route on the selected device.
    @discardableResult
    public func maximizeDevice(deviceKey: String?) -> Bool {
        open(.threadDevicePreview(thread), focus: .device(key: deviceKey))
    }

    /// A running browser or desktop work-log cell: opens the source thread's live view (thread-work-log.tsx:1130-1138
    /// uses the cell's sourceThreadId, which may be a child thread). The float card opens its tab the same way.
    @discardableResult
    public func openLiveView(sourceThreadId: String?, tabId: String?, surface: RemoteBrowserSurface = .browser) -> Bool {
        let target = GoatThreadRef(environmentId: thread.environmentId, threadId: sourceThreadId ?? thread.threadId)
        return open(.threadBrowserPreview(target), focus: .browser(tabId: surface == .desktop ? nil : tabId, surface: surface))
    }

    private func open(_ route: GoatRoute, focus: LivePreviewFocus) -> Bool {
        guard navigator.navigate(route), let layer = navigator.presentations.last, layer.root == route else { return false }
        requests.record(focus, layer: layer.id)
        return true
    }
}

extension LiveSurfaceActions {
    /// A site or browser tab opens the browser surface, every other target the desktop (RN `thread-work-log.tsx:1109-1127`).
    public nonisolated static func surface(for kind: ThreadScreenCellTargetKind?) -> RemoteBrowserSurface {
        kind == .site || kind == .browser ? .browser : .desktop
    }

    /// Opens the live view of a running computer-use step. Nil when the step is not running or no live view is registered,
    /// so a row never shows a control that does nothing.
    public static func liveStepAction(
        for activity: ThreadFeedActivity, thread: GoatThreadRef?, navigator: GoatNavigator?
    ) -> (() -> Void)? {
        guard let cell = activity.screenCell, cell.status == .running, activity.lifecycle == .inProgress,
              let thread, let navigator else { return nil }
        let actions = LiveSurfaceActions(thread: thread, navigator: navigator)
        guard actions.canOpenBrowserPreview else { return nil }
        return { actions.openLiveView(sourceThreadId: nil, tabId: nil, surface: surface(for: cell.targetKind)) }
    }
}
