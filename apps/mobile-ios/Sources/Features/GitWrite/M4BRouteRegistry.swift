import Foundation

/// Canonical route identifiers for GOAT 2 Native M4-B parity domain surfaces.
/// Disjoint from M4-A (`DiffViewer`, `FilesBrowser`, `Terminal`, `PullRequests`) so `M3-INT`
/// can register both sets in the navigation shell without merge conflicts.
public enum M4BRoute: String, CaseIterable, Identifiable, Sendable, Hashable {
    case gitWrite = "m4b/git-write"
    case notes = "m4b/notes"
    case memory = "m4b/memory"
    case mediaStudio = "m4b/media-studio"
    case liveView = "m4b/live-view"

    public var id: String { rawValue }

    /// Canonical deep-link / shell route path mirrored 1:1 on Android.
    public var routePath: String { rawValue }

    /// Stable Rust `M1-H2` parity domain key matching `FfiParityDomain`.
    public var domainKey: String {
        switch self {
        case .gitWrite:
            return "git_write"
        case .notes:
            return "notes"
        case .memory:
            return "memory"
        case .mediaStudio:
            return "media_studio"
        case .liveView:
            return "live_view"
        }
    }

    public var title: String {
        switch self {
        case .gitWrite:
            return "Git Write"
        case .notes:
            return "Notes"
        case .memory:
            return "Memory"
        case .mediaStudio:
            return "Media Studio"
        case .liveView:
            return "Live View"
        }
    }

    public var subtitle: String {
        switch self {
        case .gitWrite:
            return "Stage, commit, branches, worktrees & guarded actions"
        case .notes:
            return "Searchable notes, markdown drafts & conflict resolution"
        case .memory:
            return "Shared & bot memory, honest scan status & undo queue"
        case .mediaStudio:
            return "Gallery, generation progress, preview, export & delete"
        case .liveView:
            return "Fail-closed privacy curtain, control lease & input"
        }
    }

    /// SF Symbol name used by iOS shell/library entry rows.
    public var sfSymbol: String {
        switch self {
        case .gitWrite:
            return "arrow.triangle.branch"
        case .notes:
            return "doc.text"
        case .memory:
            return "brain.head.profile"
        case .mediaStudio:
            return "photo.on.rectangle.angled"
        case .liveView:
            return "display"
        }
    }

    /// Material Rounded icon token name mirrored on Android for parity verification.
    public var androidIconToken: String {
        switch self {
        case .gitWrite:
            return "AccountTree"
        case .notes:
            return "Description"
        case .memory:
            return "Psychology"
        case .mediaStudio:
            return "PhotoLibrary"
        case .liveView:
            return "DesktopWindows"
        }
    }
}

/// Immutable descriptor returned by `M4BRouteRegistry` for shell navigation & Library cards.
public struct M4BRouteDescriptor: Identifiable, Equatable, Sendable, Hashable {
    public let route: M4BRoute
    public let routePath: String
    public let domainKey: String
    public let title: String
    public let subtitle: String
    public let sfSymbol: String
    public let androidIconToken: String
    public let hasSafetyGate: Bool

    public var id: String { routePath }

    public init(
        route: M4BRoute,
        routePath: String,
        domainKey: String,
        title: String,
        subtitle: String,
        sfSymbol: String,
        androidIconToken: String,
        hasSafetyGate: Bool
    ) {
        self.route = route
        self.routePath = routePath
        self.domainKey = domainKey
        self.title = title
        self.subtitle = subtitle
        self.sfSymbol = sfSymbol
        self.androidIconToken = androidIconToken
        self.hasSafetyGate = hasSafetyGate
    }
}

/// Dependency container bundling all 5 M4-B domain client protocols for `M3-INT` injection.
public struct M4BParityClients: Sendable {
    public let gitWrite: any GitWriteClientProtocol
    public let notes: any NotesClientProtocol
    public let memory: any MemoryClientProtocol
    public let mediaStudio: any MediaStudioClientProtocol
    public let liveView: any LiveViewClientProtocol

    public init(
        gitWrite: any GitWriteClientProtocol,
        notes: any NotesClientProtocol,
        memory: any MemoryClientProtocol,
        mediaStudio: any MediaStudioClientProtocol,
        liveView: any LiveViewClientProtocol
    ) {
        self.gitWrite = gitWrite
        self.notes = notes
        self.memory = memory
        self.mediaStudio = mediaStudio
        self.liveView = liveView
    }

    /// Deterministic in-memory preview clients matching Rust M1-H2 invariants for offline/preview shells.
    public static func preview(isOffline: Bool = false) -> M4BParityClients {
        M4BParityClients(
            gitWrite: PreviewGitWriteClient(isOffline: isOffline),
            notes: PreviewNotesClient(isOffline: isOffline),
            memory: PreviewMemoryClient(isOffline: isOffline),
            mediaStudio: PreviewMediaStudioClient(isOffline: isOffline),
            liveView: PreviewLiveViewClient(isOffline: isOffline)
        )
    }
}

/// Static route registry seam that `M3-INT` mounts into shell navigation in <= 5 lines.
public enum M4BRouteRegistry {
    /// Fixed canonical order of the 5 M4-B parity domain surfaces.
    public static let allRoutes: [M4BRoute] = [
        .gitWrite,
        .notes,
        .memory,
        .mediaStudio,
        .liveView,
    ]

    /// Descriptors for every M4-B route in canonical order.
    public static let descriptors: [M4BRouteDescriptor] = allRoutes.map { route in
        M4BRouteDescriptor(
            route: route,
            routePath: route.routePath,
            domainKey: route.domainKey,
            title: route.title,
            subtitle: route.subtitle,
            sfSymbol: route.sfSymbol,
            androidIconToken: route.androidIconToken,
            hasSafetyGate: route == .gitWrite || route == .liveView
        )
    }

    /// Look up the metadata descriptor for a route.
    public static func descriptor(for route: M4BRoute) -> M4BRouteDescriptor {
        descriptors.first { $0.route == route } ?? M4BRouteDescriptor(
            route: route,
            routePath: route.routePath,
            domainKey: route.domainKey,
            title: route.title,
            subtitle: route.subtitle,
            sfSymbol: route.sfSymbol,
            androidIconToken: route.androidIconToken,
            hasSafetyGate: route == .gitWrite || route == .liveView
        )
    }

    /// Resolve a canonical route path (trimmed, optional leading slash tolerated).
    public static func resolve(path: String) -> M4BRoute? {
        let normalized = path
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            .lowercased()
        return allRoutes.first { $0.routePath == normalized }
    }

    /// Resolve a route by its Rust `M1-H2` domain key (`git_write`, `notes`, `memory`, `media_studio`, `live_view`).
    public static func resolve(domainKey: String) -> M4BRoute? {
        let normalized = domainKey.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return allRoutes.first { $0.domainKey == normalized }
    }

    /// Returns `true` when `path` belongs to M4-B (strictly disjoint from M4-A routes).
    public static func handles(path: String) -> Bool {
        resolve(path: path) != nil
    }
}
