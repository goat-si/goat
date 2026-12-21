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
 * Compose-safe two-phase design (mirroring Compose Foundation's `BasicTextField(String)`):
 * - [previewExternal] is **100% pure** (reads state, performs zero mutations) and is safe to call
 *   directly during composition, even when Compose aborts and restarts a frame.
 * - [commitExternal] commits the snapshot and bookkeeping updates inside `SideEffect` once the
 *   composition frame actually lands.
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
     * Pure composition-phase preview of the reconciled [TextFieldValue]. Mutates NO snapshot or
     * bookkeeping state, so aborted/restarted Compose frames can never drop an external update.
     */
    fun previewExternal(
        externalText: String,
        externalRevision: Long = lastExternalRevision,
    ): TextFieldValue {
        val current = value
        if (externalRevision != lastExternalRevision) {
            return if (current.text != externalText || current.composition != null) {
                TextFieldValue(
                    text = externalText,
                    selection = TextRange(externalText.length),
                    composition = null,
                )
            } else {
                current
            }
        }
        if (externalText == current.text) return current
        if (externalText == lastObservedExternal) return current
        if (pendingLocalTexts.any { it == externalText }) return current
        return TextFieldValue(
            text = externalText,
            selection = TextRange(externalText.length),
            composition = null,
        )
    }

    /**
     * Commits external reconciliation after a Compose frame succeeds (invoke inside `SideEffect`).
     */
    fun commitExternal(
        externalText: String,
        externalRevision: Long = lastExternalRevision,
    ) {
        val current = value
        if (externalRevision != lastExternalRevision) {
            lastExternalRevision = externalRevision
            lastObservedExternal = externalText
            pendingLocalTexts.clear()
            if (current.text != externalText || current.composition != null) {
                value = TextFieldValue(
                    text = externalText,
                    selection = TextRange(externalText.length),
                    composition = null,
                )
            }
            return
        }

        if (externalText == current.text) {
            lastObservedExternal = externalText
            pendingLocalTexts.clear()
            return
        }

        if (externalText == lastObservedExternal) {
            return
        }

        val matchIndex = pendingLocalTexts.indexOfFirst { it == externalText }
        if (matchIndex >= 0) {
            repeat(matchIndex + 1) { pendingLocalTexts.removeFirst() }
            lastObservedExternal = externalText
            return
        }

        pendingLocalTexts.clear()
        lastObservedExternal = externalText
        value = TextFieldValue(
            text = externalText,
            selection = TextRange(externalText.length),
            composition = null,
        )
    }

    /** Convenience helper for synchronous non-Compose callers and unit tests. */
    fun reconcileExternal(
        externalText: String,
        externalRevision: Long = lastExternalRevision,
    ): TextFieldValue {
        commitExternal(externalText = externalText, externalRevision = externalRevision)
        return value
    }
}
