package si.goat.mobile.designsystem.components

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

private const val MAX_PENDING_LOCAL_COMPOSER_EDITS = 64

/**
 * Reconciles Compose [TextFieldValue] (preserving active Hangul/CJK IME `composition` and cursor
 * `selection`) with externally observed draft text across rapid streaming and tool-call
 * recompositions.
 *
 * Why this exists: Jetpack Compose's `BasicTextField(value: String, ...)` derives a fresh
 * `TextFieldValue` from the controlled `String` on every recomposition. When incoming tool-call or
 * feed updates recompose the composer while the ViewModel's `StateFlow` still carries a previous
 * frame's `draftText` (or a delayed echo of an earlier keystroke), the controlled `String`
 * overwrites the active `TextFieldValue`, clobbering Hangul IME composition, bouncing typed
 * syllables, and jumping the cursor.
 *
 * Reconciliation rules:
 * 1. Explicit [externalRevision] bump (Send clear, `/clear`, popover insert, draft restore):
 *    replaces local text immediately and moves the caret to the end with `composition = null`.
 * 2. `externalText == value.text`: external state caught up to local text -> acknowledges all
 *    pending local edits while keeping exact `selection` and active IME `composition`.
 * 3. `externalText == lastObservedExternal`: unrelated tool-call/feed recomposition -> no-op.
 * 4. `externalText` matches an earlier entry in `pendingLocalTexts` (FIFO): delayed stale echo of
 *    an earlier keystroke while the user already typed ahead -> prunes through that match and
 *    keeps local text, `selection`, and `composition` untouched.
 * 5. Any other `externalText` change: genuine external mutation -> replaces local text cleanly.
 */
internal class ComposerTextFieldSynchronizer(
    initialText: String,
    initialExternalRevision: Long = 0L,
) {
    var value: TextFieldValue by mutableStateOf(
        TextFieldValue(
            text = initialText,
            selection = TextRange(initialText.length),
            composition = null,
        ),
    )
        private set

    private var lastObservedExternal: String = initialText
    private var lastExternalRevision: Long = initialExternalRevision
    private val pendingLocalTexts = ArrayDeque<String>()

    /**
     * Applies a local editor/IME update. Returns the new text string only when the text content
     * actually changed (selection/composition-only updates return `null` to avoid ViewModel churn).
     */
    fun onLocalChange(next: TextFieldValue): String? {
        val previousText = value.text
        value = next
        if (next.text == previousText) return null
        pendingLocalTexts.addLast(next.text)
        while (pendingLocalTexts.size > MAX_PENDING_LOCAL_COMPOSER_EDITS) {
            pendingLocalTexts.removeFirst()
        }
        return next.text
    }

    /**
     * Reconciles externally provided [externalText] and [externalRevision] against the local
     * [TextFieldValue], preserving active IME composition and cursor selection across unrelated
     * tool-call recompositions and delayed keystroke echoes.
     */
    fun reconcileExternal(
        externalText: String,
        externalRevision: Long = lastExternalRevision,
    ): TextFieldValue {
        if (externalRevision != lastExternalRevision) {
            lastExternalRevision = externalRevision
            lastObservedExternal = externalText
            pendingLocalTexts.clear()
            if (value.text != externalText || value.composition != null) {
                value = TextFieldValue(
                    text = externalText,
                    selection = TextRange(externalText.length),
                    composition = null,
                )
            }
            return value
        }

        if (externalText == value.text) {
            lastObservedExternal = externalText
            pendingLocalTexts.clear()
            return value
        }

        if (externalText == lastObservedExternal) {
            return value
        }

        val matchIndex = pendingLocalTexts.indexOfFirst { it == externalText }
        if (matchIndex >= 0) {
            repeat(matchIndex + 1) { pendingLocalTexts.removeFirst() }
            lastObservedExternal = externalText
            return value
        }

        pendingLocalTexts.clear()
        lastObservedExternal = externalText
        value = TextFieldValue(
            text = externalText,
            selection = TextRange(externalText.length),
            composition = null,
        )
        return value
    }
}
