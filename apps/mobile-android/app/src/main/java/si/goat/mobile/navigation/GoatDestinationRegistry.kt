package si.goat.mobile.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateMapOf

/**
 * Maps RN route names to the native screens that draw them. A feature lane registers its screen with one
 * line in `ui/workspace/WorkspaceDestinations.kt`:
 *
 * ```
 * register(GoatRouteName.SettingsUsage) { _ -> UsageScreen(coreClient) }
 * ```
 *
 * The navigator refuses a route with no registration ([GoatNavigator.onUnregisteredRoute]): nothing opens,
 * and debug builds throw, so a missing screen is never covered by a placeholder.
 */
class GoatDestinationRegistry {
    private class Destination(
        val canDraw: (GoatRoute) -> Boolean,
        val content: @Composable (GoatRoute) -> Unit,
    )

    // Snapshot state, so an entry point gated on canOpen appears when its screen registers.
    private val destinations = mutableStateMapOf<GoatRouteName, Destination>()

    /** Registers a screen that draws every route with this name. */
    fun register(name: GoatRouteName, content: @Composable (GoatRoute) -> Unit) {
        destinations[name] = Destination({ true }, content)
    }

    /**
     * Registers a screen that draws only some params of a route, used while a route's params are split
     * between lanes (for example `Thread` drafts versus existing threads).
     */
    fun registerPartial(
        name: GoatRouteName,
        canDraw: (GoatRoute) -> Boolean,
        content: @Composable (GoatRoute) -> Unit,
    ) {
        destinations[name] = Destination(canDraw, content)
    }

    fun unregister(name: GoatRouteName) {
        destinations.remove(name)
    }

    fun isRegistered(name: GoatRouteName): Boolean = destinations.containsKey(name)

    val registeredNames: Set<GoatRouteName> get() = destinations.keys.toSet()

    fun canDraw(route: GoatRoute): Boolean = destinations[route.name]?.canDraw?.invoke(route) == true

    /** Draws the route. The navigator only puts drawable routes on the stack. */
    @Composable
    fun Content(route: GoatRoute) {
        val destination = checkNotNull(destinations[route.name]) { "No screen registered for ${route.name.rnName}" }
        destination.content(route)
    }
}
