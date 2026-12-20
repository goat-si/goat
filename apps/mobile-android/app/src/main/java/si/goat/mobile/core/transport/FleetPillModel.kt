package si.goat.mobile.core.transport

enum class FleetPillDot { MUTED, ATTENTION, ONLINE }
data class FleetPillPresentation(val label: String, val accessibilityLabel: String, val dot: FleetPillDot, val serverIcon: Boolean)

/** RN apps/mobile/src/features/fleet/MachinePill.tsx:27-54. */
fun fleetPillPresentation(name: String?, online: Int, total: Int, needsYou: Int): FleetPillPresentation {
    val label = if (total == 0) "Pair machine" else name ?: "All machines"
    val dot = when { total == 0 -> FleetPillDot.MUTED; needsYou > 0 -> FleetPillDot.ATTENTION; online > 0 -> FleetPillDot.ONLINE; else -> FleetPillDot.MUTED }
    return FleetPillPresentation(if (total == 0) label else "$label · $online/$total",
        if (total == 0) label else "$label, $online of $total online", dot, total > 1 && name == null)
}
