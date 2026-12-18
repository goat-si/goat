import Foundation
import SwiftUI

/// Canonical routes owned by M4-C so `M3-INT` can plug all 5 surfaces into shell navigation in 5 lines.
public enum M4CRoute: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable {
    case settings
    case machines
    case fleetControl = "fleet"
    case notifications
    case diagnostics

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .settings: return "Settings"
        case .machines: return "Machines & Connections"
        case .fleetControl: return "Bot & Fleet Control"
        case .notifications: return "Notifications"
        case .diagnostics: return "Diagnostics"
        }
    }

    public var sfSymbol: String {
        switch self {
        case .settings: return "gearshape"
        case .machines: return "desktopcomputer"
        case .fleetControl: return "cpu"
        case .notifications: return "bell.badge"
        case .diagnostics: return "stethoscope"
        }
    }

    public var canonicalPath: String {
        "/m4c/\(rawValue)"
    }
}

/// Aggregated service container passed into `M4CScreenFactory` with fail-closed cutover helper.
public struct M4CServiceContainer: Sendable {
    public let settings: any SettingsServiceProtocol
    public let machines: any MachinesServiceProtocol
    public let fleetControl: any FleetControlServiceProtocol
    public let notifications: any NotificationsServiceProtocol
    public let diagnostics: any DiagnosticsServiceProtocol
    public let biometricAuthorizer: any BiometricApprovalAuthorizer
    public let identity: GoatAppIdentity

    public init(
        settings: any SettingsServiceProtocol,
        machines: any MachinesServiceProtocol,
        fleetControl: any FleetControlServiceProtocol,
        notifications: any NotificationsServiceProtocol,
        diagnostics: any DiagnosticsServiceProtocol,
        biometricAuthorizer: any BiometricApprovalAuthorizer = FailClosedBiometricAuthorizer(),
        identity: GoatAppIdentity = .preview
    ) {
        self.settings = settings
        self.machines = machines
        self.fleetControl = fleetControl
        self.notifications = notifications
        self.diagnostics = diagnostics
        self.biometricAuthorizer = biometricAuthorizer
        self.identity = identity
    }

    /// Honest fail-closed default before M1-INT UniFFI native bindings are linked.
    public static func unconfigured(identity: GoatAppIdentity = .current()) -> M4CServiceContainer {
        M4CServiceContainer(
            settings: UnconfiguredSettingsService(),
            machines: UnconfiguredMachinesService(),
            fleetControl: UnconfiguredFleetControlService(),
            notifications: UnconfiguredNotificationsService(),
            diagnostics: UnconfiguredDiagnosticsService(),
            biometricAuthorizer: FailClosedBiometricAuthorizer(),
            identity: identity
        )
    }

    /// Deterministic stateful preview container for interactive shell previews and QA.
    public static func preview(
        identity: GoatAppIdentity = .preview,
        biometricAuthorizer: any BiometricApprovalAuthorizer = FailClosedBiometricAuthorizer()
    ) -> M4CServiceContainer {
        M4CServiceContainer(
            settings: PreviewSettingsService(),
            machines: PreviewMachinesService(),
            fleetControl: PreviewFleetControlService(),
            notifications: PreviewNotificationsService(),
            diagnostics: PreviewDiagnosticsService(),
            biometricAuthorizer: biometricAuthorizer,
            identity: identity
        )
    }

    /// Wraps every M4-C service behind `BootstrapCutoverGate` so no surface can bypass cutover.
    public func cutoverGated(using gate: BootstrapCutoverGate) -> M4CServiceContainer {
        M4CServiceContainer(
            settings: CutoverGatedSettingsService(underlying: settings, cutoverGate: gate),
            machines: CutoverGatedMachinesService(underlying: machines, cutoverGate: gate),
            fleetControl: CutoverGatedFleetControlService(underlying: fleetControl, cutoverGate: gate),
            notifications: CutoverGatedNotificationsService(underlying: notifications, cutoverGate: gate),
            diagnostics: CutoverGatedDiagnosticsService(underlying: diagnostics, cutoverGate: gate),
            biometricAuthorizer: biometricAuthorizer,
            identity: identity
        )
    }
}

/// Strict fail-closed route metadata and URI resolver for all M4-C screens.
public enum M4CRouteRegistry {
    public static let allRoutes: [M4CRoute] = M4CRoute.allCases

    private static let allowedSchemes: Set<String> = [
        "goat2",
        "goat2-native",
        "goat2-native-dev",
    ]

    /// Parses a clean GOAT URI (`goat2://settings`) or canonical `/m4c/<route>` path.
    /// Rejects userinfo, ports, non-empty paths, traversal, percent encoding, query, and fragments.
    public static func resolve(uriOrPath raw: String) -> M4CRoute? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              !trimmed.contains("%"),
              !trimmed.contains("\\"),
              !trimmed.contains("?"),
              !trimmed.contains("#"),
              trimmed.unicodeScalars.allSatisfy({ $0.value > 0x20 && $0.value < 0x7F }) else {
            return nil
        }

        if trimmed.hasPrefix("/m4c/") {
            let parts = trimmed.split(separator: "/").map(String.init)
            guard parts.count == 2, parts[0] == "m4c" else { return nil }
            return route(forSlug: parts[1].lowercased())
        }

        guard let components = URLComponents(string: trimmed),
              let scheme = components.scheme?.lowercased(),
              allowedSchemes.contains(scheme),
              components.user == nil,
              components.password == nil,
              components.port == nil,
              components.query == nil,
              components.fragment == nil,
              components.percentEncodedPath.isEmpty || components.percentEncodedPath == "/",
              let host = components.host?.lowercased() else {
            return nil
        }
        return route(forSlug: host)
    }

    private static func route(forSlug slug: String) -> M4CRoute? {
        switch slug {
        case "settings":
            return .settings
        case "machines", "connections":
            return .machines
        case "fleet", "fleet-control", "bots-control":
            return .fleetControl
        case "notifications", "alerts":
            return .notifications
        case "diagnostics", "health":
            return .diagnostics
        default:
            return nil
        }
    }
}

/// Callbacks supplied by the host shell (`M3-INT`) when mounting M4-C screens.
public struct M4CScreenCallbacks: Sendable {
    public let onNavigateBack: (@MainActor @Sendable () -> Void)?
    public let onAppearanceApplied: (@MainActor @Sendable (AppearancePreference) -> Void)?
    public let onPairNewMachine: (@MainActor @Sendable () -> Void)?
    public let onOpenDeepLink: (@MainActor @Sendable (NotificationDeepLinkTarget) -> Void)?
    public let onExportReady: (@MainActor @Sendable (RedactedDiagnosticsExport) -> Void)?

    public init(
        onNavigateBack: (@MainActor @Sendable () -> Void)? = nil,
        onAppearanceApplied: (@MainActor @Sendable (AppearancePreference) -> Void)? = nil,
        onPairNewMachine: (@MainActor @Sendable () -> Void)? = nil,
        onOpenDeepLink: (@MainActor @Sendable (NotificationDeepLinkTarget) -> Void)? = nil,
        onExportReady: (@MainActor @Sendable (RedactedDiagnosticsExport) -> Void)? = nil
    ) {
        self.onNavigateBack = onNavigateBack
        self.onAppearanceApplied = onAppearanceApplied
        self.onPairNewMachine = onPairNewMachine
        self.onOpenDeepLink = onOpenDeepLink
        self.onExportReady = onExportReady
    }
}

/// 5-line entry seam factory instantiating state-retaining SwiftUI route containers for any `M4CRoute`.
@MainActor
public struct M4CScreenFactory {
    public let services: M4CServiceContainer
    public let callbacks: M4CScreenCallbacks

    public init(
        services: M4CServiceContainer,
        callbacks: M4CScreenCallbacks = M4CScreenCallbacks()
    ) {
        self.services = services
        self.callbacks = callbacks
    }

    @ViewBuilder
    public func makeView(for route: M4CRoute) -> some View {
        switch route {
        case .settings:
            M4CSettingsRouteContainer(services: services, callbacks: callbacks)
        case .machines:
            M4CMachinesRouteContainer(services: services, callbacks: callbacks)
        case .fleetControl:
            M4CFleetRouteContainer(services: services, callbacks: callbacks)
        case .notifications:
            M4CNotificationsRouteContainer(services: services, callbacks: callbacks)
        case .diagnostics:
            M4CDiagnosticsRouteContainer(services: services, callbacks: callbacks)
        }
    }
}

private struct M4CSettingsRouteContainer: View {
    @State private var viewModel: SettingsViewModel
    let callbacks: M4CScreenCallbacks

    init(services: M4CServiceContainer, callbacks: M4CScreenCallbacks) {
        _viewModel = State(
            initialValue: SettingsViewModel(
                service: services.settings,
                biometricAuthorizer: services.biometricAuthorizer
            )
        )
        self.callbacks = callbacks
    }

    var body: some View {
        SettingsScreenView(
            viewModel: viewModel,
            onNavigateBack: callbacks.onNavigateBack,
            onAppearanceApplied: callbacks.onAppearanceApplied
        )
    }
}

private struct M4CMachinesRouteContainer: View {
    @State private var viewModel: MachinesViewModel
    let callbacks: M4CScreenCallbacks

    init(services: M4CServiceContainer, callbacks: M4CScreenCallbacks) {
        _viewModel = State(initialValue: MachinesViewModel(service: services.machines))
        self.callbacks = callbacks
    }

    var body: some View {
        MachinesScreenView(
            viewModel: viewModel,
            onNavigateBack: callbacks.onNavigateBack,
            onPairNewMachine: callbacks.onPairNewMachine
        )
    }
}

private struct M4CFleetRouteContainer: View {
    @State private var viewModel: FleetControlViewModel
    let callbacks: M4CScreenCallbacks

    init(services: M4CServiceContainer, callbacks: M4CScreenCallbacks) {
        _viewModel = State(initialValue: FleetControlViewModel(service: services.fleetControl))
        self.callbacks = callbacks
    }

    var body: some View {
        FleetControlScreenView(
            viewModel: viewModel,
            onNavigateBack: callbacks.onNavigateBack
        )
    }
}

private struct M4CNotificationsRouteContainer: View {
    @State private var viewModel: NotificationsViewModel
    let callbacks: M4CScreenCallbacks

    init(services: M4CServiceContainer, callbacks: M4CScreenCallbacks) {
        _viewModel = State(initialValue: NotificationsViewModel(service: services.notifications))
        self.callbacks = callbacks
    }

    var body: some View {
        NotificationsScreenView(
            viewModel: viewModel,
            onNavigateBack: callbacks.onNavigateBack,
            onOpenDeepLink: callbacks.onOpenDeepLink
        )
    }
}

private struct M4CDiagnosticsRouteContainer: View {
    @State private var viewModel: DiagnosticsViewModel
    let callbacks: M4CScreenCallbacks

    init(services: M4CServiceContainer, callbacks: M4CScreenCallbacks) {
        _viewModel = State(
            initialValue: DiagnosticsViewModel(
                service: services.diagnostics,
                identity: services.identity
            )
        )
        self.callbacks = callbacks
    }

    var body: some View {
        DiagnosticsScreenView(
            viewModel: viewModel,
            onNavigateBack: callbacks.onNavigateBack,
            onExportReady: callbacks.onExportReady
        )
    }
}
