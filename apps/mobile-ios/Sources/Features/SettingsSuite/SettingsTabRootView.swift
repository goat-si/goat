import Observation
import SwiftUI

/// The Settings tab's root: the RN Settings list in its own navigation stack. The shell mounts this type for the
/// Settings workspace tab (RN `selectTab("settings")`, AccountMenuPopover.tsx:206-212) and calls
/// `settingsClosed()` when the tab closes. Pages this lane builds push here; routes other lanes own (Decision inbox,
/// Add Environment) leave through `onExternalRoute`.
public struct SettingsTabRootView: View {
    @State private var model: SettingsHubViewModel
    @State private var router: SettingsRouter
    private let isOpen: Bool
    private let embedsNavigationStack: Bool

    public init(
        client: any GoatCoreClientProtocol,
        preferences: SettingsPreferences,
        capabilities: SettingsHostCapabilities = .notExposed,
        destinations: SettingsPageDestinations = SettingsPageDestinations(),
        isOpen: Bool = true,
        embedsNavigationStack: Bool = true,
        onExternalRoute: @escaping @MainActor (SettingsRouteRequest) -> Void
    ) {
        self.isOpen = isOpen
        self.embedsNavigationStack = embedsNavigationStack
        let router = SettingsRouter(destinations: destinations, onExternalRoute: onExternalRoute)
        _router = State(initialValue: router)
        _model = State(initialValue: SettingsHubViewModel(
            loadMachines: SettingsHubViewModel.machinesLoader(client: client),
            preferences: preferences,
            capabilities: capabilities,
            permissionReader: SettingsTabRootView.permissionReader,
            onOpen: { router.open($0) }
        ))
    }

    public var body: some View {
        Group {
            if embedsNavigationStack {
                NavigationStack(path: $router.path) {
                    SettingsHubView(model: model)
                        .navigationDestination(for: SettingsRouteRequest.self) { request in
                            if let page = router.destinations.page(for: request, onOpen: router.open) {
                                page
                            }
                        }
                }
            } else {
                // Hosted as the workspace's Settings tab: the shell's NavigationStack (typed [GoatRoute]) already
                // encloses this view, and a second stack nested inside it crashes SwiftUI on the next push
                // (NavigationColumnState.boundPathChange). Settings pages then push through GoatNavigator.
                SettingsHubView(model: model)
            }
        }
        // The workspace keeps this tab mounted while hidden, so closing is a change of isOpen, not a disappear.
        .onChange(of: isOpen) { _, open in
            if !open { settingsClosed() }
        }
    }

    /// The shell calls this when the Settings tab closes (scope and checklist review reset, RN behaviour).
    public func settingsClosed() {
        model.settingsClosed()
        router.path.removeAll()
    }

    private static var permissionReader: any SettingsNotificationPermissionReading {
        #if canImport(UserNotifications)
        SystemNotificationPermissionReader()
        #else
        UnsupportedNotificationPermissionReader()
        #endif
    }
}

/// Owns the Settings stack path and decides where each request goes.
@Observable
@MainActor
public final class SettingsRouter {
    public var path: [SettingsRouteRequest] = []
    @ObservationIgnored let destinations: SettingsPageDestinations
    @ObservationIgnored private let onExternalRoute: @MainActor (SettingsRouteRequest) -> Void

    public init(destinations: SettingsPageDestinations, onExternalRoute: @escaping @MainActor (SettingsRouteRequest) -> Void) {
        self.destinations = destinations
        self.onExternalRoute = onExternalRoute
    }

    /// Pushes a page this lane has built, hands another lane's route to the shell, and ignores a route whose page
    /// has not been registered yet (the sub-screen pull request registers them).
    public func open(_ request: SettingsRouteRequest) {
        if destinations.canOpen(request.name) {
            path.append(request)
        } else if request.name.owner == .external {
            onExternalRoute(request)
        }
    }
}

/// The pages this lane builds, by route. PR1 registers none.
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
