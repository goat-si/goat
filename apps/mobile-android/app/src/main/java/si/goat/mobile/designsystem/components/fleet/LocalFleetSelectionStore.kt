package si.goat.mobile.designsystem.components.fleet

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.core.transport.FleetPreferences
import si.goat.mobile.core.transport.FleetSelectionStore

/** RN fleetModel.ts:728-806. Tab hosts provide one store before creating any tab state. */
val LocalFleetSelectionStore = staticCompositionLocalOf<FleetSelectionStore?> { null }

@Composable
internal fun rememberFleetPreferences(): FleetPreferences {
    val app = LocalContext.current.applicationContext
    return remember(app) { FleetPreferences(app.getSharedPreferences("goat.fleet.ui", Context.MODE_PRIVATE)) }
}

/** Standalone hosts without a workspace use the same preferences as the app shell. */
@Composable
internal fun rememberFleetSelectionStore(storage: FleetPreferences = rememberFleetPreferences()): FleetSelectionStore {
    val shared = LocalFleetSelectionStore.current
    if (shared != null) return shared
    return remember(storage) { FleetSelectionStore(storage) }
}
