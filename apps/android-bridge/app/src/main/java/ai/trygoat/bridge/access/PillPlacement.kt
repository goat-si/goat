package ai.trygoat.bridge.access

enum class PillEdge { TOP, BOTTOM }

/** The straight line a finger of the host follows. A tap starts and ends at the same point. */
data class TouchPath(val x1: Int, val y1: Int, val x2: Int, val y2: Int) {
    /** Clips the line against [area]. What is left, if anything, lies inside. */
    fun crosses(area: Bounds): Boolean {
        var from = 0f
        var to = 1f
        val dx = (x2 - x1).toFloat()
        val dy = (y2 - y1).toFloat()
        val sides = listOf(
            -dx to (x1 - area.left).toFloat(),
            dx to (area.right - x1).toFloat(),
            -dy to (y1 - area.top).toFloat(),
            dy to (area.bottom - y1).toFloat(),
        )
        for ((direction, distance) in sides) {
            if (direction == 0f) {
                if (distance < 0) return false
                continue
            }
            val at = distance / direction
            if (direction < 0) from = maxOf(from, at) else to = minOf(to, at)
            if (from > to) return false
        }
        return true
    }
}

/** Where the control pill sits so that a touch of the host does not land on it. */
class PillPlacement(
    private val screen: ScreenSize,
    private val pillWidth: Int,
    private val pillHeight: Int,
    private val inset: Int,
    private val gap: Int,
) {
    /** The edge to use for [path], or null when the path runs through the pill at both edges. */
    fun edgeFor(current: PillEdge, path: TouchPath): PillEdge? = edgeFor(current, listOf(path))

    /** The edge that stays clear of every segment in [paths], or null when both edges are crossed. */
    fun edgeFor(current: PillEdge, paths: List<TouchPath>): PillEdge? {
        val other = if (current == PillEdge.TOP) PillEdge.BOTTOM else PillEdge.TOP
        return listOf(current, other).firstOrNull { candidate ->
            val box = area(candidate)
            paths.none { it.crosses(box) }
        }
    }

    private fun area(edge: PillEdge): Bounds {
        val top = if (edge == PillEdge.TOP) inset else screen.height - inset - pillHeight
        val left = (screen.width - pillWidth) / 2
        return Bounds(left - gap, top - gap, left + pillWidth + gap, top + pillHeight + gap)
    }
}
