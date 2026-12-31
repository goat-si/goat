package si.goat.mobile.features.secrets

import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.features.inbox.InboxSecretProvider

/** Shorter insertions are typing. The shortest key the scanner knows is longer. */
private const val MIN_PASTED_CHARS = 12

/** Takes keys out of text that was put into the message at once, before the draft sees it. Null leaves the text alone. */
internal val LocalComposerSecretPaste = staticCompositionLocalOf<((String) -> ComposerPasteRoute)?> { null }

/**
 * The field value without the keys that [after] added to [before], or null when it added none. It does not rely on the cursor
 * alone: a keyboard can commit a paste over the word it is composing, and autofill replaces everything.
 */
internal fun withoutPastedKeys(before: TextFieldValue, after: TextFieldValue, route: (String) -> ComposerPasteRoute): TextFieldValue? {
    val old = before.text
    val new = after.text
    val pasted = insertedAtSelection(before, after)
    if (pasted != null && ComposerSecretScanner.detect(new.substring(pasted.start, pasted.end)).isNotEmpty()) {
        return withRouted(after, pasted.start, pasted.end, route)
    }
    val prefix = old.commonPrefixWith(new).length
    val suffix = old.substring(prefix).commonSuffixWith(new.substring(prefix)).length
    var start = prefix
    var end = new.length - suffix
    if (end - start < MIN_PASTED_CHARS) return null
    // A key can begin or end with letters that were there before. One that was there as a whole stays: the person chose it as text.
    val added = ComposerSecretScanner.detect(new).filter { it.start < end && it.end > start && it.value !in old }
    if (added.isEmpty()) return null
    start = minOf(start, added.minOf { it.start })
    end = maxOf(end, added.maxOf { it.end })
    return withRouted(after, start, end, route)
}

/** The part of [after] that replaced the selection of [before], when the change was exactly that. */
private fun insertedAtSelection(before: TextFieldValue, after: TextFieldValue): TextRange? {
    val start = before.selection.min
    val end = after.selection.end
    val tail = before.text.length - before.selection.max
    val exact = end - start >= MIN_PASTED_CHARS && after.text.length - end == tail &&
        after.text.regionMatches(0, before.text, 0, start) &&
        after.text.regionMatches(end, before.text, before.selection.max, tail)
    return if (exact) TextRange(start, end) else null
}

private fun withRouted(after: TextFieldValue, start: Int, end: Int, route: (String) -> ComposerPasteRoute): TextFieldValue? {
    val new = after.text
    val kept = when (val result = route(new.substring(start, end))) {
        ComposerPasteRoute.PlainText -> return null
        is ComposerPasteRoute.FilledRequest -> result.remainingText
        is ComposerPasteRoute.HeldAsChips -> result.remainingText
    }
    val cursor = after.selection.end.let { if (it >= end) it - (end - start) + kept.length else minOf(it, start + kept.length) }
    return TextFieldValue(new.substring(0, start) + kept + new.substring(end), TextRange(cursor))
}

/**
 * The same for the sheet that edits a sent message. Its keys become names of that message at once: they are not offered to the next one,
 * and they never fill a request that is hidden behind the sheet.
 */
internal fun takeKeysIntoEdit(threadKey: String, before: TextFieldValue, after: TextFieldValue, names: List<String>): Pair<TextFieldValue, List<String>> {
    var added = emptyList<String>()
    val kept = withoutPastedKeys(before, after) { text ->
        val store = PendingComposerSecretsStore.shared
        val key = secretThreadKey("", threadKey)
        store.routePaste(key, text, mayFillRequest = false).also {
            if (it is ComposerPasteRoute.HeldAsChips) {
                added = it.names
                store.markSent(key, added)
            }
        }
    }
    return (kept ?: after) to (names + added).distinct()
}

/** The keys that travel with one message, each by its name or 1Password reference. They are fixed when the person taps send. */
class ComposerSecretMessage internal constructor(
    private val store: PendingComposerSecretsStore?,
    private val threadKey: String,
    private val chips: List<PendingComposerSecretChip>,
) {
    /** A command is read by its exact words, so it carries no names. */
    fun outgoing(text: String): String = if (carries(text)) ComposerSecretReferences.withTokens(text, chips.map { it.messageToken }) else text

    /** The host took the message, or it waits in the outbox: its keys leave the composer but can still answer a request. */
    fun accepted(text: String) {
        val store = store ?: return
        if (!carries(text)) return
        val names = chips.map { it.name }
        if (Looper.myLooper() == Looper.getMainLooper()) store.markSent(threadKey, names)
        else Handler(Looper.getMainLooper()).post { store.markSent(threadKey, names) }
    }

    private fun carries(text: String) = chips.isNotEmpty() && !text.trimStart().startsWith("/")

    companion object {
        private val none = ComposerSecretMessage(null, "", emptyList())

        /** [thread] is the environment id and the thread id. */
        fun forThread(thread: Pair<String, String>): ComposerSecretMessage {
            val store = PendingComposerSecretsStore.sharedIfUsed ?: return none
            val threadKey = secretThreadKey(thread.first, thread.second)
            return ComposerSecretMessage(store, threadKey, store.unsent(threadKey))
        }
    }
}

/** What the thread composer needs for secrets besides the text field. */
@Stable
internal class ThreadComposerSecrets(val threadKey: String, private val store: PendingComposerSecretsStore) {
    var sheetOpen by mutableStateOf(false)

    fun open() { sheetOpen = true }

    /** `/secret` typed in full opens the sheet instead of being sent as a message. */
    fun opensFor(draft: String, clearDraft: () -> Unit): Boolean {
        if (draft.trim() != "/secret") return false
        clearDraft()
        open()
        return true
    }

    /** Keeps reference markup out of the text field. Returns null when [draft] has none. */
    fun takeMarkupOut(draft: String): Restored? {
        val stripped = ComposerSecretReferences.strip(draft)
        if (stripped.names.isEmpty()) return null
        return Restored(stripped.text, missing = stripped.names.filterNot { store.restore(threadKey, it) })
    }

    /** Keys that wait to go with the next message, which may then have no other text. */
    @Composable
    fun areWaiting(): Boolean {
        val chips by remember(this) { store.chips(threadKey) }.collectAsStateWithLifecycle()
        return chips.any { !it.sent }
    }

    fun takeExpiredNames(): List<String> = store.takeExpiredNames(threadKey)

    data class Restored(val text: String, val missing: List<String>)
}

@Composable
internal fun rememberThreadComposerSecrets(environmentId: String, threadId: String): ThreadComposerSecrets {
    val store = LocalPendingSecretsStore.current
    return remember(store, environmentId, threadId) { ThreadComposerSecrets(secretThreadKey(environmentId, threadId), store) }
}

/**
 * The chips above the thread's text field and the sheet that adds one. It also takes secret markup out of [draft], for example
 * after a waiting message was opened again for editing.
 */
@Composable
internal fun ThreadComposerSecretsSlot(
    secrets: ThreadComposerSecrets,
    draft: String,
    isSending: Boolean,
    providers: List<InboxSecretProvider>,
    onDraftChange: (String) -> Unit,
    onNotice: (String) -> Unit,
) {
    val text = rememberSecretVaultText()
    val currentDraft by rememberUpdatedState(draft)
    LaunchedEffect(secrets, draft, isSending) {
        if (isSending) return@LaunchedEffect
        val restored = secrets.takeMarkupOut(draft) ?: return@LaunchedEffect
        onDraftChange(restored.text)
        if (restored.missing.isNotEmpty()) onNotice(text.keysGone(restored.missing.joinToString(", ")))
    }
    val waiting = secrets.areWaiting()
    LaunchedEffect(secrets, waiting) {
        if (waiting) return@LaunchedEffect
        secrets.takeExpiredNames().takeIf { it.isNotEmpty() }?.let { onNotice(text.keysGone(it.joinToString(", "))) }
    }
    ComposerSecretChipStrip(
        threadKey = secrets.threadKey,
        onPasteAsText = { value -> onDraftChange(if (currentDraft.isBlank()) value else currentDraft.trimEnd() + " " + value) },
        modifier = Modifier.padding(horizontal = GoatLayout.ComposerScreenInset),
    )
    if (secrets.sheetOpen) ComposerAddSecretSheet(secrets.threadKey, providers, onDismiss = { secrets.sheetOpen = false })
}

/** Lock chips for the keys a sent message named. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SentSecretChips(names: List<String>) {
    if (names.isEmpty()) return
    val text = rememberSecretVaultText()
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        names.forEach { name ->
            SecretNameChip(name, Modifier.clearAndSetSemantics { contentDescription = text.sentChip(name) }, onCard = true)
        }
    }
}
