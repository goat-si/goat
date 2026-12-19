package si.goat.mobile.ui.components.fleet

import androidx.compose.runtime.staticCompositionLocalOf
import si.goat.mobile.core.FleetSelectionStore

/** One fleet selection store shared by workspace tabs. */
val LocalFleetSelectionStore = staticCompositionLocalOf<FleetSelectionStore?> { null }
