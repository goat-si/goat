import Observation
import SwiftUI

/// The Settings tab's root: the RN Settings list in its own navigation stack. The shell mounts this type for the
/// Settings workspace tab (RN `selectTab("settings")`, AccountMenuPopover.tsx:206-212) and calls
/// `settingsClosed()` when the tab closes. Pages this lane builds push here (Legal opens full screen); routes other
/// lanes own (Decision inbox, Add Environment) leave through `onExternalRoute`.
public struct SettingsTabRootView: View {
    @State private var model: SettingsHubViewModel
    @State private var router: SettingsRouter
    private let isOpen: Bool
    private let embedsNavigationStack: Bool

    public init(
        client: any GoatCoreClientProtocol,
        preferences: SettingsPreferences,
        identity: GoatAppIdentity = .current(),
        capabilities: SettingsHostCapabilities = .notExposed,
        destinations: SettingsPageDestinations? = nil,
        onOpenFleet: @escaping @MainActor () -> Void = {},
        isOpen: Bool = true,
        embedsNavigationStack: Bool = true,
        onOpenInShell: (@MainActor (SettingsRouteRequest) -> Void)? = nil,
        onExternalRoute: @escaping @MainActor (SettingsRouteRequest) -> Void
    ) {
        self.isOpen = isOpen
        self.embedsNavigationStack = embedsNavigationStack
        let box = SettingsHubModelBox()
        let resolved = destinations ?? .live(SettingsPageContext(
            client: client,
            preferences: preferences,
            identity: identity,
            machines: { box.model?.machines.map(SettingsMachineRecord.init(hubMachine:)) ?? [] },
            onOpenFleet: onOpenFleet
        ))
        let router = SettingsRouter(destinations: resolved, onExternalRoute: onExternalRoute)
        // Hosted in the workspace shell, the hub's rows open pages through the shell's navigator.
        let open: @MainActor (SettingsRouteRequest) -> Void = onOpenInShell ?? { router.open($0) }
        let model = SettingsHubViewModel(
            loadMachines: SettingsHubViewModel.machinesLoader(client: client),
            preferences: preferences,
            capabilities: capabilities,
            permissionReader: SettingsTabRootView.permissionReader,
            onOpen: open
        )
        box.model = model
        _router = State(initialValue: router)
        _model = State(initialValue: model)
    }

    public var body: some View {
        Group {
            if embedsNavigationStack {
                standaloneStack
            } else {
                // Hosted as the workspace's Settings tab: the shell's NavigationStack (typed [GoatRoute]) already
                // encloses this view; a second stack nested inside it crashes SwiftUI on the next push
                // (NavigationColumnState.boundPathChange). Pages push through onOpenInShell instead.
                SettingsHubView(model: model)
            }
        }
        // The workspace keeps the tab mounted while hidden, so closing is a change of isOpen, not a disappear.
        .onChange(of: isOpen) { _, open in
            if !open { settingsClosed() }
        }
    }

    private var standaloneStack: some View {
        NavigationStack(path: $router.path) {
            SettingsHubView(model: model)
                .navigationDestination(for: SettingsRouteRequest.self) { request in
                    if let page = router.destinations.page(for: request, onOpen: router.open) {
                        page
                    }
                }
        }
        #if os(iOS)
        .fullScreenCover(item: $router.fullScreen) { request in
            router.destinations.page(for: request, onOpen: router.open)
        }
        #else
        .sheet(item: $router.fullScreen) { request in
            router.destinations.page(for: request, onOpen: router.open)
        }
        #endif
    }

    /// The shell calls this when the Settings tab closes (scope and checklist review reset, RN behaviour).
    public func settingsClosed() {
        model.settingsClosed()
        router.path.removeAll()
        router.fullScreen = nil
    }

    private static var permissionReader: any SettingsNotificationPermissionReading {
        #if canImport(UserNotifications)
        SystemNotificationPermissionReader()
        #else
        UnsupportedNotificationPermissionReader()
        #endif
    }
}

@MainActor
private final class SettingsHubModelBox {
    weak var model: SettingsHubViewModel?
}

extension SettingsMachineRecord {
    /// The hub's view of a machine, for pages that list machines.
    init(hubMachine machine: SettingsHubMachine) {
        self.init(
            id: machine.id,
            label: machine.label,
            hostAddress: machine.hostAddress,
            status: machine.isOnline ? .online : machine.hasConnectionError ? .authExpired : .offline
        )
    }
}

extension SettingsRouteRequest: Identifiable {
    public var id: String {
        ([name.rawValue] + params.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }).joined(separator: "&")
    }
}

/// Owns the Settings stack path and decides where each request goes.
@Observable
@MainActor
public final class SettingsRouter {
    public var path: [SettingsRouteRequest] = []
    /// A route RN presents as a full-screen modal (Legal).
    public var fullScreen: SettingsRouteRequest?
    @ObservationIgnored let destinations: SettingsPageDestinations
    @ObservationIgnored private let onExternalRoute: @MainActor (SettingsRouteRequest) -> Void

    public init(destinations: SettingsPageDestinations, onExternalRoute: @escaping @MainActor (SettingsRouteRequest) -> Void) {
        self.destinations = destinations
        self.onExternalRoute = onExternalRoute
    }

    /// Pushes a page this lane has built (or presents it full screen when RN does), hands another lane's route to
    /// the shell, and ignores a route with no page here (hidden on GOAT 2 or not built in this lane).
    public func open(_ request: SettingsRouteRequest) {
        if destinations.canOpen(request.name) {
            if request.name.presentation == .fullScreenModal {
                fullScreen = request
            } else {
                path.append(request)
            }
        } else if request.name.owner == .external {
            onExternalRoute(request)
        }
    }
}

/// The pages this lane builds, by route.
public struct SettingsPageDestinations {
    public typealias Builder = @MainActor (SettingsRouteRequest, @escaping @MainActor (SettingsRouteRequest) -> Void) -> AnyView
    private let builders: [SettingsRouteName: Builder]

    public init(builders: [SettingsRouteName: Builder] = [:]) {
        self.builders = builders
    }

    public func canOpen(_ name: SettingsRouteName) -> Bool {
        builders[name] != nil
    }

    @MainActor
    func page(for request: SettingsRouteRequest, onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void) -> AnyView? {
        builders[request.name]?(request, onOpen)
    }
}

/// Platforms without UserNotifications report notifications as unsupported (RN "unsupported").
struct UnsupportedNotificationPermissionReader: SettingsNotificationPermissionReading {
    func currentPermission() async -> SettingsNotificationPermission { .unsupported }
}
