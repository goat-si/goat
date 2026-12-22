package si.goat.mobile.features.git

import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineKind

/** What came of turning a displayed hunk into a patch. */
internal sealed interface GitHunkPatch {
    data class Ready(val patch: String) : GitHunkPatch

    /** The file no longer has the lines the hunk shows. */
    data object Stale : GitHunkPatch

    /** The hunk cannot be framed as a patch (an unusual path, or nothing changed). */
    data object Unsupported : GitHunkPatch
}

/**
 * Builds the standalone patch of one displayed hunk for git_apply_patch, as packages/goat2-client
 * src/shared/hunkPatch.ts does on desktop.
 *
 * The diff viewer splits contents on newlines, so a file that ends in a newline shows one empty line that is not in
 * the file, and that line can even be paired with a real blank line of the other side. The builder therefore checks
 * every row against the exact contents of both sides and writes only lines that exist.
 */
internal object GitHunkPatchBuilder {
    private const val NO_NEWLINE_MARKER = "\\ No newline at end of file"

    private class Side(text: String) {
        private val shown = text.split('\n')
        private val endsWithNewline = text.endsWith('\n')
        private val count = if (text.isEmpty() || endsWithNewline) shown.size - 1 else shown.size

        fun shows(number: Int, content: String): Boolean = shown.getOrNull(number - 1) == content
        fun has(number: Int?): Boolean = number != null && number in 1..count
        fun lacksNewline(number: Int): Boolean = number == count && !endsWithNewline
    }

    fun build(path: String, hunk: DiffHunkItem, oldText: String, newText: String): GitHunkPatch {
        if (!isPatchablePath(path)) return GitHunkPatch.Unsupported
        val old = Side(oldText)
        val new = Side(newText)
        val body = StringBuilder()
        var oldStart = 0
        var newStart = 0
        var oldCount = 0
        var newCount = 0
        var changed = false

        fun emit(prefix: Char, content: String, oldLine: Int?, newLine: Int?) {
            oldLine?.let { if (oldCount++ == 0) oldStart = it }
            newLine?.let { if (newCount++ == 0) newStart = it }
            if (prefix != ' ') changed = true
            body.append(prefix).append(content).append('\n')
            if ((oldLine != null && old.lacksNewline(oldLine)) || (newLine != null && new.lacksNewline(newLine))) {
                body.append(NO_NEWLINE_MARKER).append('\n')
            }
        }

        for (line in hunk.lines) {
            if (line.kind == DiffLineKind.NO_NEWLINE) continue
            val oldLine = line.oldLine
            val newLine = line.newLine
            if (oldLine != null && !old.shows(oldLine, line.content)) return GitHunkPatch.Stale
            if (newLine != null && !new.shows(newLine, line.content)) return GitHunkPatch.Stale
            val inOld = old.has(oldLine)
            val inNew = new.has(newLine)
            if (inOld && inNew && old.lacksNewline(oldLine!!) == new.lacksNewline(newLine!!)) {
                emit(' ', line.content, oldLine, newLine)
            } else {
                // On one side only, or the same text with a different end of file: git sees a change here.
                if (inOld) emit('-', line.content, oldLine, null)
                if (inNew) emit('+', line.content, null, newLine)
            }
        }
        if (!changed) return GitHunkPatch.Unsupported
        return GitHunkPatch.Ready(
            "diff --git a/$path b/$path\n--- a/$path\n+++ b/$path\n" +
                "@@ -$oldStart,$oldCount +$newStart,$newCount @@\n" + body,
        )
    }

    /** Git quotes paths with control characters, quotes or backslashes, and the host refuses those headers. */
    private fun isPatchablePath(path: String): Boolean =
        path.isNotEmpty() && !path.startsWith('/') && path.none { it.isISOControl() || it == '"' || it == '\\' || it == ':' } &&
            path.split('/').none { it.isEmpty() || it == "." || it == ".." }
}
