package si.goat.mobile.ui.workspace

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.core.FleetKeyValueStore
import si.goat.mobile.core.FleetPreferences
import si.goat.mobile.core.FleetSelectionStore
import si.goat.mobile.ui.components.fleet.LocalFleetSelectionStore

/** One store for every tab in this workspace, retained across recomposition. */
@Composable
internal fun WorkspaceFleetSelection(content: @Composable (FleetKeyValueStore) -> Unit) {
    val context = LocalContext.current
    val storage = remember(context) { FleetPreferences(context.getSharedPreferences("goat.fleet.ui", 0)) }
    val store = remember(storage) { FleetSelectionStore(storage) }
    CompositionLocalProvider(LocalFleetSelectionStore provides store) { content(storage) }
}
