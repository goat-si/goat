package si.goat.mobile.features.threads.detail

import androidx.compose.ui.graphics.Color
import si.goat.mobile.designsystem.theme.GoatColorTokens

/**
 * Semantic diff line washes derived directly from DESIGN.md §9 AA Diff Washes
 * (`rgba(22, 163, 74, 0.11)` / `rgba(34, 197, 94, 0.12)` added;
 * `rgba(220, 38, 38, 0.10)` / `rgba(239, 68, 68, 0.13)` removed) scoped here while
 * `ui/theme/GoatTokens.kt` is owned by Wave 7B.
 */
private object ThreadDiffWashTokens {
    val lightAdd = Color(0x1C16A34A)
    val darkAdd = Color(0x1F22C55E)
    val lightRemove = Color(0x1ADC2626)
    val darkRemove = Color(0x21EF4444)

    fun addWash(isDark: Boolean): Color = if (isDark) darkAdd else lightAdd
    fun removeWash(isDark: Boolean): Color = if (isDark) darkRemove else lightRemove
    fun hunkWash(colors: GoatColorTokens): Color = colors.focus.copy(alpha = if (colors.isDark) 0.12f else 0.08f)
}

internal enum class DiffLineKind {
    FILE_HEADER,
    HUNK_HEADER,
    ADDED,
    REMOVED,
    CONTEXT,
}

internal data class DiffLineVisualStyle(
    val foreground: Color,
    val background: Color,
    val isBold: Boolean = false,
)

private fun isUnifiedDiffFileHeader(line: String): Boolean =
    line == "+++" ||
        line == "---" ||
        line.startsWith("+++ ") ||
        line.startsWith("+++\t") ||
        line.startsWith("--- ") ||
        line.startsWith("---\t") ||
        line.startsWith("diff --git ") ||
        line.startsWith("index ")

/**
 * Classifies unified diff lines so `+++`/`---` file headers outside a hunk are never misclassified
 * as content additions/deletions, while in-hunk lines like `--- SQL comment`, `+++counter;`, and
 * `---counter;` stay classified accurately as content lines (Audit-N2 P0-6).
 */
internal fun classifyDiffLine(line: String, inHunk: Boolean = false): DiffLineKind = when {
    line.startsWith("diff --git ") || line.startsWith("index ") -> DiffLineKind.FILE_HEADER
    !inHunk && isUnifiedDiffFileHeader(line) -> DiffLineKind.FILE_HEADER
    line.startsWith("@@") -> DiffLineKind.HUNK_HEADER
    line.startsWith("+") -> DiffLineKind.ADDED
    line.startsWith("-") -> DiffLineKind.REMOVED
    else -> DiffLineKind.CONTEXT
}

internal fun classifyDiffLines(lines: List<String>): List<DiffLineKind> {
    var inHunk = false
    return lines.map { line ->
        val kind = classifyDiffLine(line, inHunk = inHunk)
        when (kind) {
            DiffLineKind.HUNK_HEADER -> inHunk = true
            DiffLineKind.FILE_HEADER -> inHunk = false
            else -> Unit
        }
        kind
    }
}

internal fun diffLineVisualStyle(
    kind: DiffLineKind,
    colors: GoatColorTokens,
): DiffLineVisualStyle = when (kind) {
    DiffLineKind.FILE_HEADER -> DiffLineVisualStyle(
        foreground = colors.foreground,
        background = Color.Transparent,
        isBold = true,
    )
    DiffLineKind.HUNK_HEADER -> DiffLineVisualStyle(
        foreground = colors.focus,
        background = ThreadDiffWashTokens.hunkWash(colors),
    )
    DiffLineKind.ADDED -> DiffLineVisualStyle(
        foreground = if (colors.isDark) colors.diffAddForeground else colors.statusOnline,
        background = ThreadDiffWashTokens.addWash(colors.isDark),
    )
    DiffLineKind.REMOVED -> DiffLineVisualStyle(
        foreground = if (colors.isDark) colors.diffRemoveForeground else colors.danger,
        background = ThreadDiffWashTokens.removeWash(colors.isDark),
    )
    DiffLineKind.CONTEXT -> DiffLineVisualStyle(
        foreground = colors.foregroundMuted,
        background = Color.Transparent,
    )
}
