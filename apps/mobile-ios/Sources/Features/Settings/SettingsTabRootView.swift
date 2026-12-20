import Observation
import SwiftUI

/// The Settings tab's root: the RN Settings list. The app registers it for RN's `Settings` route, which the
/// account menu's Settings row selects in place (RN `selectTab("settings")`, AccountMenuPopover.tsx:206-212), and
/// hosts it inside the shell's one NavigationStack (`embedsNavigationStack: false`): every page then opens through
/// `onRoute` on the app navigator, which registers this lane's pages. Tests and previews embed their own stack.
/// A row shows only when its route can open (`canOpenRoute`, default: the pages passed in), so no row is inert.
public struct SettingsTabRootView: View {
    @State private var model: SettingsHubViewModel
    @State private var router: SettingsRouter
    private let isOpen: Bool
    private let scopeStore: SettingsScopeStore
    private let embedsNavigationStack: Bool

    public init(
        client: any GoatCoreClientProtocol,
        preferences: SettingsPreferences,
        identity: GoatAppIdentity = .current(),
        capabilities: SettingsHostCapabilities = .notExposed,
        destinations: SettingsPageDestinations? = nil,
        isOpen: Bool = true,
        embedsNavigationStack: Bool = true,
        canOpenRoute: (@MainActor (SettingsRouteName) -> Bool)? = nil,
        fleetSheet: SettingsFleetSheetBuilder? = nil,
        scopeStore: SettingsScopeStore = .app,
        onRoute: @escaping @MainActor (SettingsRouteRequest) -> Void
    ) {
        self.isOpen = isOpen
        self.scopeStore = scopeStore
        self.embedsNavigationStack = embedsNavigationStack
        let box = SettingsHubModelBox()
        let resolved = destinations ?? .live(SettingsPageContext(
            client: client,
            preferences: preferences,
            identity: identity,
            machines: { box.model?.machines.map(SettingsMachineRecord.init(hubMachine:)) ?? [] },
            fleetSheet: fleetSheet,
            scope: scopeStore
        ))
        let router = SettingsRouter(destinations: resolved, ownsStack: embedsNavigationStack, onRoute: onRoute)
        // Dynamic loader: evaluates `client.canLoadProjectOverview` (or awaits post-cutover live resolution)
        // at async load/refresh time rather than capturing it synchronously pre-cutover.
        let projectGroupsLoader: (@MainActor () async throws -> [SettingsProjectGroup]) = {
            let snapshot = try await client.loadProjectOverviewSnapshot()
            return snapshot.groups.map {
                SettingsProjectGroup(key: $0.key, label: $0.label, archived: $0.archived)
            }
        }
        let model = SettingsHubViewModel(
            loadMachines: SettingsHubViewModel.machinesLoader(client: client),
            preferences: preferences,
            capabilities: capabilities,
            permissionReader: SettingsTabRootView.permissionReader,
            probeBotHome: { try await client.loadBotSettingsHome().supported },
            loadProjectGroups: projectGroupsLoader,
            probeMemoryReachability: { try await client.loadMemoryReachability() },
            canOpen: canOpenRoute ?? { resolved.canOpen($0) },
            scopeStore: scopeStore,
            onReconnectMachine: { machineID in
                _ = try? await client.reconnectMachine(id: machineID)
            },
            onOpen: { router.open($0) }
        )
        box.model = model
        _router = State(initialValue: router)
        _model = State(initialValue: model)
    }

    public var body: some View {
        let resolvedLocale = GoatL10n.resolveAppLocale(preference: model.preferences.document.resolvedLanguage)
        let _ = {
            if model.preferences === SettingsPreferences.app {
                GoatL10n.syncActiveLocaleIfNeeded(resolvedLocale)
            }
        }()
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
                #if os(iOS)
                .fullScreenCover(item: $router.fullScreen) { request in
                    router.destinations.page(for: request, onOpen: router.open)
                }
                #else
                .sheet(item: $router.fullScreen) { request in
                    router.destinations.page(for: request, onOpen: router.open)
                }
                #endif
            } else {
                // Hosted as the workspace's Settings tab: the shell's NavigationStack (typed [GoatRoute]) already
                // encloses this view, and a second stack nested inside it crashes SwiftUI on the next push
                // (NavigationColumnState.boundPathChange). Settings pages then open through GoatNavigator.
                SettingsHubView(model: model)
            }
        }
        .environment(\.locale, resolvedLocale)
        .settingsScopeSession(scopeStore)
        // The workspace keeps this tab mounted while hidden, so closing is a change of isOpen, not a disappear.
        .onChange(of: isOpen) { _, open in
            if !open { settingsClosed() }
        }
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

/// Decides where each request goes. With its own stack it pushes this lane's pages (Legal full screen); hosted in
/// the shell it hands every request to `onRoute`, and the app navigator opens it with RN's presentation.
@Observable
@MainActor
public final class SettingsRouter {
    public var path: [SettingsRouteRequest] = []
    /// A route RN presents as a full-screen modal (Legal), when this view owns its stack.
    public var fullScreen: SettingsRouteRequest?
    @ObservationIgnored let destinations: SettingsPageDestinations
    @ObservationIgnored private let ownsStack: Bool
    @ObservationIgnored private let onRoute: @MainActor (SettingsRouteRequest) -> Void

    public init(destinations: SettingsPageDestinations, ownsStack: Bool = true, onRoute: @escaping @MainActor (SettingsRouteRequest) -> Void) {
        self.destinations = destinations
        self.ownsStack = ownsStack
        self.onRoute = onRoute
    }

    public func open(_ request: SettingsRouteRequest) {
        guard ownsStack else {
            onRoute(request)
            return
        }
        if destinations.canOpen(request.name) {
            if request.name.presentation == .fullScreenModal {
                fullScreen = request
            } else {
                path.append(request)
            }
        } else if request.name.owner == .external {
            onRoute(request)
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

    /// The route names this lane can draw (the app registers each with its navigator).
    public var routeNames: [SettingsRouteName] {
        Array(builders.keys)
    }

    @MainActor
    public func page(for request: SettingsRouteRequest, onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void) -> AnyView? {
        builders[request.name]?(request, onOpen)
    }
}

/// Platforms without UserNotifications report notifications as unsupported (RN "unsupported").
struct UnsupportedNotificationPermissionReader: SettingsNotificationPermissionReading {
    func currentPermission() async -> SettingsNotificationPermission { .unsupported }
}
