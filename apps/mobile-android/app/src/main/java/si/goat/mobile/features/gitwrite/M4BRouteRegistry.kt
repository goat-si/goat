package si.goat.mobile.features.gitwrite

import si.goat.mobile.features.liveview.LiveViewClient
import si.goat.mobile.features.liveview.PreviewLiveViewClient
import si.goat.mobile.features.mediastudio.MediaStudioClient
import si.goat.mobile.features.mediastudio.PreviewMediaStudioClient
import si.goat.mobile.features.memory.MemoryClient
import si.goat.mobile.features.memory.PreviewMemoryClient
import si.goat.mobile.features.notes.NotesClient
import si.goat.mobile.features.notes.PreviewNotesClient

/**
 * Canonical route identifiers for GOAT 2 Native M4-B parity domain surfaces.
 * 1:1 mirror of iOS SSOT `M4BRoute` and strictly disjoint from M4-A
 * (`DiffViewer`, `FilesBrowser`, `Terminal`, `PullRequests`) so `M3-INT`
 * can register both sets in the navigation shell without merge conflicts.
 */
enum class M4BRoute(
    val routePath: String,
    val domainKey: String,
    val title: String,
    val subtitle: String,
    val sfSymbol: String,
    val androidIconToken: String,
) {
    GIT_WRITE(
        routePath = "m4b/git-write",
        domainKey = "git_write",
        title = "Git Write",
        subtitle = "Stage, commit, branches, worktrees & guarded actions",
        sfSymbol = "arrow.triangle.branch",
        androidIconToken = "AccountTree",
    ),
    NOTES(
        routePath = "m4b/notes",
        domainKey = "notes",
        title = "Notes",
        subtitle = "Searchable notes, markdown drafts & conflict resolution",
        sfSymbol = "doc.text",
        androidIconToken = "Description",
    ),
    MEMORY(
        routePath = "m4b/memory",
        domainKey = "memory",
        title = "Memory",
        subtitle = "Shared & bot memory, honest scan status & undo queue",
        sfSymbol = "brain.head.profile",
        androidIconToken = "Psychology",
    ),
    MEDIA_STUDIO(
        routePath = "m4b/media-studio",
        domainKey = "media_studio",
        title = "Media Studio",
        subtitle = "Gallery, generation progress, preview, export & delete",
        sfSymbol = "photo.on.rectangle.angled",
        androidIconToken = "PhotoLibrary",
    ),
    LIVE_VIEW(
        routePath = "m4b/live-view",
        domainKey = "live_view",
        title = "Live View",
        subtitle = "Fail-closed privacy curtain, control lease & input",
        sfSymbol = "display",
        androidIconToken = "DesktopWindows",
    ),
    ;

    val id: String
        get() = routePath
}

/**
 * Immutable descriptor returned by [M4BRouteRegistry] for shell navigation & Library cards.
 * 1:1 mirror of iOS SSOT `M4BRouteDescriptor`.
 */
data class M4BRouteDescriptor(
    val route: M4BRoute,
    val routePath: String,
    val domainKey: String,
    val title: String,
    val subtitle: String,
    val sfSymbol: String,
    val androidIconToken: String,
    val hasSafetyGate: Boolean,
) {
    val id: String
        get() = routePath
}

/**
 * Dependency container bundling all 5 M4-B domain client interfaces for `M3-INT` injection.
 * 1:1 mirror of iOS SSOT `M4BParityClients`.
 */
data class M4BParityClients(
    val gitWrite: GitWriteClient,
    val notes: NotesClient,
    val memory: MemoryClient,
    val mediaStudio: MediaStudioClient,
    val liveView: LiveViewClient,
) {
    companion object {
        /** Deterministic in-memory preview clients matching Rust M1-H2 invariants for preview/offline shells. */
        fun preview(isOffline: Boolean = false): M4BParityClients = M4BParityClients(
            gitWrite = PreviewGitWriteClient(initialOffline = isOffline),
            notes = PreviewNotesClient(isOffline = isOffline),
            memory = PreviewMemoryClient(isOffline = isOffline),
            mediaStudio = PreviewMediaStudioClient(isOffline = isOffline),
            liveView = PreviewLiveViewClient(isOffline = isOffline),
        )
    }
}

/**
 * Static route registry seam that `M3-INT` mounts into shell navigation in <= 5 lines.
 * 1:1 mirror of iOS SSOT `M4BRouteRegistry`.
 */
object M4BRouteRegistry {
    /** Fixed canonical order of the 5 M4-B parity domain surfaces. */
    val allRoutes: List<M4BRoute> = listOf(
        M4BRoute.GIT_WRITE,
        M4BRoute.NOTES,
        M4BRoute.MEMORY,
        M4BRoute.MEDIA_STUDIO,
        M4BRoute.LIVE_VIEW,
    )

    /** Descriptors for every M4-B route in canonical order. */
    val descriptors: List<M4BRouteDescriptor> = allRoutes.map { route ->
        M4BRouteDescriptor(
            route = route,
            routePath = route.routePath,
            domainKey = route.domainKey,
            title = route.title,
            subtitle = route.subtitle,
            sfSymbol = route.sfSymbol,
            androidIconToken = route.androidIconToken,
            hasSafetyGate = route == M4BRoute.GIT_WRITE || route == M4BRoute.LIVE_VIEW,
        )
    }

    /** Look up the metadata descriptor for a route. */
    fun descriptor(route: M4BRoute): M4BRouteDescriptor =
        descriptors.first { it.route == route }

    /** Resolve a canonical route path (trimmed, optional leading/trailing slash tolerated). */
    fun resolvePath(path: String): M4BRoute? {
        val normalized = path.trim().trim('/').lowercase()
        return allRoutes.firstOrNull { it.routePath == normalized }
    }

    /** Resolve a route by its Rust `M1-H2` domain key (`git_write`, `notes`, `memory`, `media_studio`, `live_view`). */
    fun resolveDomainKey(domainKey: String): M4BRoute? {
        val normalized = domainKey.trim().lowercase()
        return allRoutes.firstOrNull { it.domainKey == normalized }
    }

    /** Returns `true` when [path] belongs to M4-B (strictly disjoint from M4-A routes). */
    fun handlesPath(path: String): Boolean = resolvePath(path) != null
}
