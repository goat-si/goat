package ai.trygoat.bridge.access

enum class PillEdge { TOP, BOTTOM }

/** Where the control pill sits so that a touch of the host does not land on it. */
class PillPlacement(private val screenHeight: Int, private val pillHeight: Int, private val inset: Int, private val gap: Int) {
    /** The edge to use for a touch between [fromY] and [toY], or null when the touch crosses both. */
    fun edgeFor(current: PillEdge, fromY: Int, toY: Int): PillEdge? {
        val other = if (current == PillEdge.TOP) PillEdge.BOTTOM else PillEdge.TOP
        return listOf(current, other).firstOrNull { edge -> toY < band(edge).first || fromY > band(edge).last }
    }

    private fun band(edge: PillEdge): IntRange = when (edge) {
        PillEdge.TOP -> 0..(inset + pillHeight + gap)
        PillEdge.BOTTOM -> (screenHeight - inset - pillHeight - gap)..screenHeight
    }
}

