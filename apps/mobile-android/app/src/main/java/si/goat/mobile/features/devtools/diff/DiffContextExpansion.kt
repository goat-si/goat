package si.goat.mobile.features.devtools.diff

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind

/** Lines one tap reveals on one side of a gap. */
internal const val DIFF_CONTEXT_STEP = 20

/** Both sides of the open file, as the diff was made from them. */
data class DiffFileLines(val old: List<String>, val new: List<String>) {
    companion object {
        /** The file sides in a `vcs_diff_file_contents` answer; null when it carries a patch, or a binary file. */
        fun parse(rawJson: String): DiffFileLines? {
            val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
            val contents = root.optJSONObject("contents")
                ?: root.optJSONObject("pullRequestDiffFileContents")
                ?: root.takeIf { it.has("oldContents") && it.has("newContents") }
                ?: return null
            if (contents.optBoolean("binary") || contents.optBoolean("isBinary")) return null
            fun side(key: String) = if (contents.isNull(key)) emptyList() else contents.optString(key).let { text ->
                if (text.isEmpty()) emptyList() else text.split('\n')
            }
            return DiffFileLines(side("oldContents"), side("newContents"))
        }
    }
}

/** How much of a gap is shown: lines after the hunk above it and lines before the hunk below it. */
data class DiffContextReveal(val afterPrevious: Int = 0, val beforeNext: Int = 0)

/**
 * The unchanged lines between two hunks, or outside the first and last one. [index] is the hunk below it; the gap after
 * the last hunk has the number of hunks as its index.
 */
data class DiffContextGap(
    val index: Int,
    val lines: List<DiffLineItem>,
    val hasPrevious: Boolean,
    val hasNext: Boolean,
    val reveal: DiffContextReveal = DiffContextReveal(),
) {
    private val shownAfter: Int get() = reveal.afterPrevious.coerceIn(0, lines.size)
    private val shownBefore: Int get() = reveal.beforeNext.coerceIn(0, lines.size - shownAfter)

    val hiddenCount: Int get() = lines.size - shownAfter - shownBefore
    val linesAfterPrevious: List<DiffLineItem> get() = lines.take(shownAfter)
    val linesBeforeNext: List<DiffLineItem> get() = lines.takeLast(shownBefore)
}

/**
 * The gaps of a file's diff. A gap is only offered where both sides hold the same lines, so a line shown as unchanged
 * is unchanged.
 */
internal fun diffContextGaps(
    hunks: List<DiffHunkItem>,
    file: DiffFileLines?,
    revealed: Map<Int, DiffContextReveal> = emptyMap(),
): List<DiffContextGap> {
    if (file == null || hunks.isEmpty()) return emptyList()
    val gaps = ArrayList<DiffContextGap>(hunks.size + 1)
    var oldNext = 1
    var newNext = 1
    for (index in 0..hunks.size) {
        val hunk = hunks.getOrNull(index)
        val last = hunk == null
        // A file that ends with a line break has no line after it.
        val oldEnd = hunk?.oldStart?.minus(1) ?: (file.old.size - if (file.old.lastOrNull()?.isEmpty() == true) 1 else 0)
        val newEnd = hunk?.newStart?.minus(1) ?: (file.new.size - if (file.new.lastOrNull()?.isEmpty() == true) 1 else 0)
        val count = newEnd - newNext + 1
        if (count > 0 && oldEnd - oldNext + 1 == count) {
            val lines = (0 until count).mapNotNull { offset ->
                val text = file.new.getOrNull(newNext - 1 + offset)
                if (text == null || text != file.old.getOrNull(oldNext - 1 + offset)) null
                else DiffLineItem("ctx-${newNext + offset}", DiffLineKind.CONTEXT, oldNext + offset, newNext + offset, text)
            }
            if (lines.size == count) {
                gaps.add(DiffContextGap(index, lines, hasPrevious = index > 0, hasNext = !last, revealed[index] ?: DiffContextReveal()))
            }
        }
        if (hunk != null) {
            oldNext = hunk.oldStart + hunk.oldCount
            newNext = hunk.newStart + hunk.newCount
        }
    }
    return gaps
}

/** The row that stands for the hidden lines of [gap]: a tap on it, or on an arrow, shows more of them. */
@Composable
internal fun DiffContextGapRow(gap: DiffContextGap, onReveal: (after: Int, before: Int) -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val hidden = gap.hiddenCount
    val fits = hidden <= DIFF_CONTEXT_STEP
    val showAll = { if (gap.hasPrevious) onReveal(hidden, 0) else onReveal(0, hidden) }
    Row(
        modifier = modifier.fillMaxWidth().padding(top = 10.dp).heightIn(min = GoatTokens.MinTouchTarget),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            text = pluralStringResource(R.plurals.b22_diff_show_unchanged, hidden, hidden),
            style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
            color = colors.foregroundMuted,
            modifier = Modifier.weight(1f).clickable(role = Role.Button, onClick = showAll).padding(horizontal = 10.dp, vertical = 14.dp),
        )
        if (!fits && gap.hasPrevious) {
            GapArrow(Icons.Rounded.KeyboardArrowDown, stringResource(R.string.b22_diff_more_below, DIFF_CONTEXT_STEP)) {
                onReveal(DIFF_CONTEXT_STEP, 0)
            }
        }
        if (!fits && gap.hasNext) {
            GapArrow(Icons.Rounded.KeyboardArrowUp, stringResource(R.string.b22_diff_more_above, DIFF_CONTEXT_STEP)) {
                onReveal(0, DIFF_CONTEXT_STEP)
            }
        }
    }
}

@Composable
private fun GapArrow(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, onClick: () -> Unit) {
    IconButton(onClick = onClick, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
        Icon(icon, contentDescription = label, tint = GoatTheme.colors.foregroundMuted, modifier = Modifier.size(20.dp))
    }
}
