package si.goat.mobile.core

import kotlinx.coroutines.flow.StateFlow

/** Optional hub action, RN apps/mobile/src/features/fleet/FleetSwitcherSheet.tsx:277-306. */
interface FleetHubClient {
    val fleetHubId: StateFlow<String?>
    suspend fun setFleetHub(id: String): CoreActionResult
}
