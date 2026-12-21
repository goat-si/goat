package si.goat.mobile.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.designsystem.components.fleet.LocalFleetSelectionStore
import si.goat.mobile.designsystem.components.fleet.rememberFleetPreferences
import si.goat.mobile.designsystem.components.fleet.rememberFleetSelectionStore

/** Share the machine selection and keep bot pin preferences separate from the selected machine. */
@Composable
internal fun WorkspaceFleetSelection(content: @Composable (FleetKeyValueStore) -> Unit) {
    val storage = rememberFleetPreferences()
    val store = rememberFleetSelectionStore(storage)
    CompositionLocalProvider(LocalFleetSelectionStore provides store) { content(storage) }
}
