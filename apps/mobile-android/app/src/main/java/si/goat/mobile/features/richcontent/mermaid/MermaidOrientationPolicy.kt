package si.goat.mobile.features.richcontent.mermaid

/**
 * Inline viewport width threshold (in dp) below which horizontal Mermaid flowcharts and state
 * graphs automatically reflow vertically so labels remain legible on narrow portrait phones.
 */
const val MERMAID_PORTRAIT_VERTICAL_BREAKPOINT_DP: Float = 520f

/** User orientation override for originally horizontal Mermaid diagrams. */
enum class MermaidOrientationOverride {
    AUTO,
    VERTICAL,
    ORIGINAL,
}

/** Compact monochrome toggle label and accessibility copy for direction switching. */
internal data class MermaidOrientationToggleCopy(
    val activeLabel: String,
    val toggleActionDescription: String,
    val stateDescription: String,
)

/**
 * Responsive portrait-vertical reflow policy for Mermaid diagrams on mobile viewports.
 *
 * - On narrow inline viewports (`< 520dp`), horizontal `FLOWCHART` and `STATE` diagrams (including
 *   compound subgraphs with horizontal flow) reflow `LR -> TD` and `RL -> BT`.
 * - On wide/tablet viewports (`>= 520dp`) or when explicitly toggled to [MermaidOrientationOverride.ORIGINAL],
 *   the authored horizontal orientation is preserved.
 * - Already vertical (`TD`/`BT`) diagrams without horizontal subgraphs and non-flowchart/state
 *   diagram families (`SEQUENCE`, `CLASS_DIAGRAM`, `ER_DIAGRAM`, `XY_CHART`, `UNKNOWN`) stay untouched.
 */
object MermaidOrientationPolicy {
    fun supportsPortraitVerticalReflow(diagram: ParsedMermaidDiagram): Boolean {
        if (
            diagram.diagramType != MermaidDiagramType.FLOWCHART &&
            diagram.diagramType != MermaidDiagramType.STATE
        ) {
            return false
        }
        return diagram.direction.isHorizontal ||
            diagram.subgraphs.any { it.direction?.isHorizontal == true }
    }

    fun reflowForPortraitVertical(diagram: ParsedMermaidDiagram): ParsedMermaidDiagram {
        if (!supportsPortraitVerticalReflow(diagram)) return diagram
        return diagram.copy(
            direction = diagram.direction.reflowForPortraitVertical(),
            subgraphs = diagram.subgraphs.map { subgraph ->
                val subgraphDir = subgraph.direction
                if (subgraphDir != null && subgraphDir.isHorizontal) {
                    subgraph.copy(direction = subgraphDir.reflowForPortraitVertical())
                } else {
                    subgraph
                }
            },
        )
    }

    fun shouldUsePortraitVertical(
        diagram: ParsedMermaidDiagram,
        viewportWidthDp: Float,
        override: MermaidOrientationOverride = MermaidOrientationOverride.AUTO,
    ): Boolean = shouldUsePortraitVertical(
        canReflow = supportsPortraitVerticalReflow(diagram),
        viewportWidthDp = viewportWidthDp,
        override = override,
    )

    fun shouldUsePortraitVertical(
        canReflow: Boolean,
        viewportWidthDp: Float,
        override: MermaidOrientationOverride = MermaidOrientationOverride.AUTO,
    ): Boolean {
        if (!canReflow) return false
        return when (override) {
            MermaidOrientationOverride.AUTO ->
                viewportWidthDp.isFinite() && viewportWidthDp < MERMAID_PORTRAIT_VERTICAL_BREAKPOINT_DP
            MermaidOrientationOverride.VERTICAL -> true
            MermaidOrientationOverride.ORIGINAL -> false
        }
    }

    fun nextToggleOverride(
        currentlyVertical: Boolean,
        viewportWidthDp: Float,
    ): MermaidOrientationOverride {
        val autoWouldBeVertical =
            viewportWidthDp.isFinite() && viewportWidthDp < MERMAID_PORTRAIT_VERTICAL_BREAKPOINT_DP
        val targetVertical = !currentlyVertical
        return when {
            targetVertical == autoWouldBeVertical -> MermaidOrientationOverride.AUTO
            targetVertical -> MermaidOrientationOverride.VERTICAL
            else -> MermaidOrientationOverride.ORIGINAL
        }
    }

    fun resolveLayout(
        originalLayout: MermaidLayout,
        portraitVerticalLayout: MermaidLayout?,
        viewportWidthDp: Float,
        override: MermaidOrientationOverride = MermaidOrientationOverride.AUTO,
    ): MermaidLayout {
        if (
            portraitVerticalLayout != null &&
            shouldUsePortraitVertical(
                canReflow = true,
                viewportWidthDp = viewportWidthDp,
                override = override,
            )
        ) {
            return portraitVerticalLayout
        }
        return originalLayout
    }

    internal fun toggleCopy(useVertical: Boolean, isKorean: Boolean): MermaidOrientationToggleCopy =
        if (isKorean) {
            if (useVertical) {
                MermaidOrientationToggleCopy(
                    activeLabel = "세로",
                    toggleActionDescription = "원본 가로 배치로 전환",
                    stateDescription = "세로",
                )
            } else {
                MermaidOrientationToggleCopy(
                    activeLabel = "원본",
                    toggleActionDescription = "세로 배치로 전환",
                    stateDescription = "원본",
                )
            }
        } else {
            if (useVertical) {
                MermaidOrientationToggleCopy(
                    activeLabel = "Vertical",
                    toggleActionDescription = "Switch diagram to Original layout",
                    stateDescription = "Vertical",
                )
            } else {
                MermaidOrientationToggleCopy(
                    activeLabel = "Original",
                    toggleActionDescription = "Switch diagram to Vertical layout",
                    stateDescription = "Original",
                )
            }
        }
}
