package si.goat.mobile.features.gitwrite

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.HelpOutline
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.liveview.LiveViewScreen
import si.goat.mobile.features.mediastudio.MediaStudioScreen
import si.goat.mobile.features.memory.MemoryScreen
import si.goat.mobile.features.notes.NotesScreen
import si.goat.mobile.ui.components.GoatStateCard

/**
 * Entry-seam Composable factory that `M3-INT` plugs into shell navigation in <= 5 lines:
 *
 * ```kotlin
 * val route = M4BRouteRegistry.resolvePath(path)
 * if (route != null) {
 *     M4BScreenFactory.Screen(route = route, clients = m4bClients, onBack = onBack)
 * }
 * ```
 *
 * 1:1 mirror of iOS SSOT `M4BScreenFactory`.
 */
object M4BScreenFactory {
    @Composable
    fun Screen(
        route: M4BRoute,
        clients: M4BParityClients,
        onBack: (() -> Unit)? = null,
        modifier: Modifier = Modifier,
    ) {
        when (route) {
            M4BRoute.GIT_WRITE -> GitWriteScreen(
                client = clients.gitWrite,
                onBack = onBack,
                modifier = modifier,
            )

            M4BRoute.NOTES -> NotesScreen(
                client = clients.notes,
                onBack = onBack,
                modifier = modifier,
            )

            M4BRoute.MEMORY -> MemoryScreen(
                client = clients.memory,
                onBack = onBack,
                modifier = modifier,
            )

            M4BRoute.MEDIA_STUDIO -> MediaStudioScreen(
                client = clients.mediaStudio,
                onBack = onBack,
                modifier = modifier,
            )

            M4BRoute.LIVE_VIEW -> LiveViewScreen(
                client = clients.liveView,
                onBack = onBack,
                modifier = modifier,
            )
        }
    }

    /**
     * Convenience host wrapper resolving a raw route path string into an [M4BRoute] screen,
     * rendering an honest recoverable fallback card if an unknown path is supplied.
     */
    @Composable
    fun ScreenForPath(
        path: String,
        clients: M4BParityClients,
        onBack: (() -> Unit)? = null,
        modifier: Modifier = Modifier,
    ) {
        val route = M4BRouteRegistry.resolvePath(path)
        if (route != null) {
            Screen(route = route, clients = clients, onBack = onBack, modifier = modifier)
        } else {
            Box(
                modifier = modifier
                    .fillMaxSize()
                    .padding(16.dp),
                contentAlignment = Alignment.Center,
            ) {
                GoatStateCard(
                    icon = Icons.AutoMirrored.Rounded.HelpOutline,
                    headline = "Surface not found",
                    detail = "Route '$path' is not registered in M4BRouteRegistry.",
                    primaryLabel = if (onBack != null) "Back" else null,
                    onPrimaryClick = onBack,
                )
            }
        }
    }
}
