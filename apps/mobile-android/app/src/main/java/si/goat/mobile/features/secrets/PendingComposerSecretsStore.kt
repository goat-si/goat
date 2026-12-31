package si.goat.mobile.features.secrets

import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.ProcessLifecycleOwner
import java.util.UUID
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.core.models.HostScopedThreadId

/** How long a secret survives after its screen or the whole app is out of sight. */
const val SECRET_RETENTION_MS = 120_000L
internal const val TIMER_MARGIN_MS = 50L

data class SecretRequestKey(val threadKey: String, val requestId: String) {
    companion object {
        fun of(environmentId: String, threadId: String, requestId: String) =
            SecretRequestKey(secretThreadKey(environmentId, threadId), requestId)
    }
}

/** One spelling for a thread, whether the caller has the raw id or the one that carries the host. */
fun secretThreadKey(environmentId: String, threadId: String): String {
    val parsed = HostScopedThreadId.parse(threadId, environmentId)
    return HostScopedThreadId.format(parsed.environmentId, parsed.threadId)
}

/** Where an answer stands. A card that disappears proves nothing, so there is no "sent" state here. */
enum class SecretSubmission {
    IDLE, SAVING_TO_VAULT, AWAITING, RESPONDING, NOT_SENT,

    /** The answer is being sealed, signed and sent. */
    SEALING,

    /** The computer confirmed the sealed answer. */
    DELIVERED,

    /** A sealed answer left this phone and nobody said what became of it. This request takes no other answer. */
    UNCLEAR,
}

/** The typed answer to one request. It lives outside composition and is never written to saved instance state. */
@Stable
class SecretRequestDraft internal constructor(val key: SecretRequestKey, val kind: InboxSecretKind) {
    private val fields: Map<String, TextFieldState> = when (kind) {
        InboxSecretKind.SECRET -> listOf(FIELD_SECRET)
        InboxSecretKind.LOGIN -> listOf(FIELD_USERNAME, FIELD_PASSWORD, FIELD_AUTHENTICATOR)
        InboxSecretKind.CARD -> listOf("number", "expiryMonth", "expiryYear", "cvc", "name")
    }.associateWith { TextFieldState() }

    /** The secret provider a reference is read through, or empty for a typed value. */
    var providerId by mutableStateOf("")
        private set
    var saveToVault by mutableStateOf(false)

    /** The saved card to use. Only its security code is typed then, because the Vault keeps none. */
    var savedCard by mutableStateOf<VaultChoiceItem?>(null)
        private set

    /** What the person saw when they began to answer. */
    var target by mutableStateOf<SecretAnswerTarget?>(null)
    var submission by mutableStateOf(SecretSubmission.IDLE)
        private set

    /** The request turned out to be of another kind while the person was typing, so their entry was cleared. */
    var startedOver by mutableStateOf(false)
        internal set

    /** What was typed was cleared by the two-minute rule. */
    var timedOut by mutableStateOf(false)
        internal set

    private var vaultSave: VaultSave? = null

    val hasValue: Boolean get() = fields.values.any { it.text.isNotEmpty() }
    val busy: Boolean
        get() = submission == SecretSubmission.SAVING_TO_VAULT || submission == SecretSubmission.AWAITING ||
            submission == SecretSubmission.RESPONDING || submission == SecretSubmission.SEALING || submission == SecretSubmission.DELIVERED

    fun field(name: String): TextFieldState = fields.getValue(name)

    fun values(): Map<String, String> = fields.mapValues { it.value.text.toString() }

    /** A value and a reference are different things, so switching the source starts with an empty field. */
    fun selectProvider(id: String) {
        if (id == providerId) return
        clearFields()
        providerId = id
        if (id.isNotEmpty()) saveToVault = false
    }

    /** The code of one card must not go out with another one. */
    fun selectCard(card: VaultChoiceItem?) {
        if (card?.id == savedCard?.id) return
        clearFields()
        savedCard = card
    }

    fun fill(name: String, value: CharSequence) {
        fields.getValue(name).setTextAndPlaceCursorAtEnd(value.toString())
    }

    fun beginVaultSave() { submission = SecretSubmission.SAVING_TO_VAULT }

    fun answerSent() { submission = SecretSubmission.AWAITING }

    fun notSent() { submission = SecretSubmission.NOT_SENT }

    fun beginSealing() { submission = SecretSubmission.SEALING }

    /** Nothing left this phone, so what was typed stays. */
    fun sealingStopped() { submission = SecretSubmission.IDLE }

    fun sealedDelivered() {
        clearFields()
        submission = SecretSubmission.DELIVERED
    }

    fun sealedUnclear() {
        clearFields()
        submission = SecretSubmission.UNCLEAR
    }

    /** Follows the card's `responding` flag. It ends while the card is still open only when the answer was not accepted. */
    fun onResponding(responding: Boolean) {
        when {
            responding && (submission == SecretSubmission.AWAITING || submission == SecretSubmission.NOT_SENT) ->
                submission = SecretSubmission.RESPONDING
            !responding && submission == SecretSubmission.RESPONDING -> submission = SecretSubmission.NOT_SENT
        }
    }

    /** The answer was ignored, or it failed too fast to be drawn. Either way it was not sent. */
    fun onAwaitTimeout() {
        if (submission == SecretSubmission.AWAITING) submission = SecretSubmission.NOT_SENT
    }

    /** The vault save for this exact value. A retry gets the same record, so it reuses the request id and a finished save. */
    internal fun vaultSaveFor(name: String, value: String, domain: String?): VaultSave {
        vaultSave?.let { if (it.name == name && it.domain == domain && it.value.contentEquals(value.toCharArray())) return it }
        vaultSave?.wipe()
        return VaultSave(name, domain, value.toCharArray(), "sec-" + UUID.randomUUID()).also { vaultSave = it }
    }

    private fun clearFields() = fields.values.forEach { it.wipeText() }

    internal fun clear() {
        clearFields()
        vaultSave?.wipe()
        vaultSave = null
        providerId = ""
        saveToVault = false
        savedCard = null
        target = null
        if (!busy && submission != SecretSubmission.UNCLEAR) submission = SecretSubmission.IDLE
    }

    override fun toString() = "SecretRequestDraft(${key.requestId}, [redacted])"

    companion object {
        const val FIELD_SECRET = "secret"
        const val FIELD_USERNAME = "username"
        const val FIELD_PASSWORD = "password"
        const val FIELD_AUTHENTICATOR = "authenticatorSetupKey"
    }
}

@OptIn(ExperimentalFoundationApi::class)
private fun TextFieldState.wipeText() {
    clearText()
    undoState.clearHistory()
}

internal class VaultSave(val name: String, val domain: String?, val value: CharArray, val clientRequestId: String) {
    var done = false
    fun wipe() = value.fill('\u0000')
    override fun toString() = "VaultSave([redacted])"
}

sealed interface ComposerPasteRoute {
    /** The key went into the open request. It still waits for the person to send it. */
    data class FilledRequest(val requestId: String, val remainingText: String) : ComposerPasteRoute {
        override fun toString() = "FilledRequest($requestId)"
    }

    /** The keys became chips. Only [remainingText] belongs in the message. */
    data class HeldAsChips(val remainingText: String, val names: List<String>) : ComposerPasteRoute
    data object PlainText : ComposerPasteRoute
}

enum class SecretNameProblem { INVALID, TAKEN }

/**
 * Secrets waiting to be used, in this process's memory only: keys pasted or typed for a message, and answers being typed into a
 * request card. Nothing here is written to disk, saved state or logs.
 *
 * Chip values are char arrays that are overwritten when dropped. Text fields and the JSON encoder make their own strings, which
 * the runtime frees in its own time.
 *
 * Main thread only.
 */
@Stable
class PendingComposerSecretsStore internal constructor(
    private val nowMs: () -> Long,
    private val schedule: (delayMs: Long, action: () -> Unit) -> Unit,
) {
    private class Retention(var holders: Int = 0, var leftAtMs: Long? = null)

    /** What is being typed into the sheet that adds a secret. */
    @Stable
    class NewSecret internal constructor() {
        val name = TextFieldState()
        val value = TextFieldState()
        var providerId by mutableStateOf("")

        fun clear() {
            name.wipeText()
            value.wipeText()
            providerId = ""
        }

        override fun toString() = "NewSecret([redacted])"
    }

    private class ThreadSecrets {
        val entry = NewSecret()
        val retention = Retention()
        val values = LinkedHashMap<String, CharArray>()
        val chips = MutableStateFlow<List<PendingComposerSecretChip>>(emptyList())
    }

    private class HeldDraft(val draft: SecretRequestDraft) {
        val retention = Retention()
        val openCards = ArrayList<() -> Boolean>()
    }

    private val threads = LinkedHashMap<String, ThreadSecrets>()
    private val drafts = LinkedHashMap<SecretRequestKey, HeldDraft>()
    private var appVisible = true
    private val expiredNames = HashMap<String, List<String>>()

    /** The request whose sheet is open. It stays open when the request goes away for a moment, for example with the connection. */
    var openSheet by mutableStateOf<SecretRequestKey?>(null)

    // Retention

    fun holdThread(threadKey: String): AutoCloseable = hold(thread(threadKey).retention)

    fun onAppVisible(visible: Boolean) {
        if (appVisible == visible) return
        expire()
        appVisible = visible
        allRetentions().forEach(::updateRetention)
    }

    private fun hold(retention: Retention): AutoCloseable {
        expire()
        retention.holders++
        updateRetention(retention)
        var open = true
        return AutoCloseable {
            if (open) {
                open = false
                retention.holders--
                updateRetention(retention)
            }
        }
    }

    private fun updateRetention(retention: Retention) {
        if (appVisible && retention.holders > 0) {
            retention.leftAtMs = null
        } else if (retention.leftAtMs == null) {
            retention.leftAtMs = nowMs()
            // The timer may fire a moment early, and nothing would run it again.
            schedule(SECRET_RETENTION_MS + TIMER_MARGIN_MS, ::expire)
        }
    }

    private fun allRetentions() = threads.values.map { it.retention } + drafts.values.map { it.retention }

    private fun expired(retention: Retention): Boolean =
        retention.leftAtMs.let { it != null && nowMs() - it >= SECRET_RETENTION_MS }

    /** Every read goes through here first, so a timer the system delayed cannot keep a value alive. */
    fun expire() {
        val threadEntries = threads.entries.iterator()
        while (threadEntries.hasNext()) {
            val (threadKey, secrets) = threadEntries.next()
            if (!expired(secrets.retention)) continue
            val lost = secrets.chips.value.filterNot { it.sent }.map { it.name }
            if (lost.isNotEmpty()) expiredNames[threadKey] = expiredNames[threadKey].orEmpty() + lost
            wipe(secrets)
            if (secrets.retention.holders == 0) threadEntries.remove()
        }
        val draftEntries = drafts.entries.iterator()
        while (draftEntries.hasNext()) {
            val held = draftEntries.next().value
            if (!expired(held.retention)) continue
            held.draft.timedOut = held.draft.hasValue || held.draft.timedOut
            held.draft.clear()
            if (held.retention.holders == 0) {
                if (openSheet == held.draft.key) openSheet = null
                // Forgetting this one would allow a second answer to the same request.
                if (held.draft.submission != SecretSubmission.UNCLEAR) draftEntries.remove()
            }
        }
    }

    /** The keys that were cleared before their message was sent. Each is reported once. */
    fun takeExpiredNames(threadKey: String): List<String> {
        expire()
        return expiredNames.remove(threadKey).orEmpty()
    }

    fun newSecret(threadKey: String): NewSecret {
        expire()
        return thread(threadKey).entry
    }

    // Request drafts

    fun draft(key: SecretRequestKey, kind: InboxSecretKind): SecretRequestDraft {
        expire()
        val previous = drafts[key]?.draft
        if (previous?.kind == kind) return previous
        val held = HeldDraft(SecretRequestDraft(key, kind))
        held.draft.startedOver = previous?.hasValue == true
        if (previous?.submission == SecretSubmission.UNCLEAR) held.draft.sealedUnclear()
        previous?.clear()
        drafts[key] = held
        updateRetention(held.retention)
        return held.draft
    }

    /** Marks the request card as shown. While it is open and [acceptsPaste], a pasted key fills it. */
    fun openRequest(draft: SecretRequestDraft, acceptsPaste: () -> Boolean): AutoCloseable {
        val held = drafts[draft.key]?.takeIf { it.draft === draft } ?: HeldDraft(draft).also { drafts[draft.key] = it }
        val retained = hold(held.retention)
        held.openCards += acceptsPaste
        return AutoCloseable {
            held.openCards -= acceptsPaste
            retained.close()
        }
    }

    fun clearDraft(key: SecretRequestKey) {
        drafts[key]?.draft?.clear()
    }

    // Composer chips

    fun chips(threadKey: String): StateFlow<List<PendingComposerSecretChip>> {
        expire()
        return thread(threadKey).chips.asStateFlow()
    }

    fun nameProblem(threadKey: String, name: String, value: CharSequence?, exceptId: String? = null): SecretNameProblem? = when {
        !ComposerSecretScanner.isValidSecretName(name, value) -> SecretNameProblem.INVALID
        threads[threadKey]?.chips?.value.orEmpty().any { it.name == name && it.id != exceptId && !it.sent } -> SecretNameProblem.TAKEN
        else -> null
    }

    /** Adds a key by name. With [replace], a chip of the same name gets the new value. Returns null when the name is refused. */
    fun add(
        threadKey: String,
        name: String,
        value: CharSequence,
        providerId: String = "",
        replace: Boolean = false,
        secured: Boolean = true,
    ): PendingComposerSecretChip? {
        expire()
        if (value.isBlank()) return null
        val secrets = thread(threadKey)
        val existing = secrets.chips.value.firstOrNull { it.name == name }
        when (nameProblem(threadKey, name, value)) {
            SecretNameProblem.INVALID -> return null
            SecretNameProblem.TAKEN -> if (!replace) return null
            null -> Unit
        }
        val masked = if (providerId.isEmpty()) ComposerSecretScanner.mask(value) else value.toString()
        val chip = PendingComposerSecretChip(existing?.id ?: UUID.randomUUID().toString(), name, masked, secured, providerId)
        secrets.values.put(chip.id, CharArray(value.length) { value[it] })?.fill('\u0000')
        secrets.chips.value =
            if (existing == null) secrets.chips.value + chip else secrets.chips.value.map { if (it.id == chip.id) chip else it }
        return chip
    }

    /** With [replace], this key takes over a name another chip has, and that chip goes away. */
    fun rename(threadKey: String, id: String, name: String, replace: Boolean = false): SecretNameProblem? {
        expire()
        val value = threads[threadKey]?.values?.get(id) ?: return SecretNameProblem.INVALID
        when (val problem = nameProblem(threadKey, name, String(value), exceptId = id)) {
            SecretNameProblem.INVALID -> return problem
            SecretNameProblem.TAKEN -> {
                if (!replace) return problem
            }
            null -> Unit
        }
        threads[threadKey]?.chips?.value?.firstOrNull { it.name == name && it.id != id }?.let { remove(threadKey, it.id) }
        updateChips(threadKey) { if (it.id == id) it.copy(name = name) else it }
        return null
    }

    /** The keys the next message names. */
    fun unsent(threadKey: String): List<PendingComposerSecretChip> {
        expire()
        return threads[threadKey]?.chips?.value.orEmpty().filterNot { it.sent }
    }

    fun unsentNames(threadKey: String): List<String> = unsent(threadKey).map { it.name }

    fun markSent(threadKey: String, names: Collection<String>) =
        updateChips(threadKey) { if (it.name in names) it.copy(sent = true, secured = true) else it }

    /** Puts a key back into the composer. False when this phone no longer has it. */
    fun restore(threadKey: String, name: String): Boolean {
        expire()
        if (threads[threadKey]?.chips?.value.orEmpty().none { it.name == name }) return false
        updateChips(threadKey) { if (it.name == name) it.copy(sent = false) else it }
        return true
    }

    fun secureAll(threadKey: String) = updateChips(threadKey) { it.copy(secured = true) }

    fun remove(threadKey: String, id: String) {
        val secrets = threads[threadKey] ?: return
        secrets.values.remove(id)?.fill('\u0000')
        secrets.chips.value = secrets.chips.value.filterNot { it.id == id }
    }

    fun clearThread(threadKey: String) {
        threads[threadKey]?.let(::wipe)
    }

    /** The value of one chip, or null once it has expired. */
    fun value(threadKey: String, id: String): String? {
        expire()
        return threads[threadKey]?.values?.get(id)?.let { String(it) }
    }

    // Paste

    /**
     * Decides where pasted [text] goes. A single key fills the newest open request that takes one value and is still empty, and is
     * never sent from here. Any other key becomes a chip.
     */
    fun routePaste(threadKey: String, text: String, mayFillRequest: Boolean = true): ComposerPasteRoute {
        expire()
        val found = ComposerSecretScanner.detect(text)
        if (found.isEmpty()) return ComposerPasteRoute.PlainText
        // After a failed scan the whole text counts as a key. It must not answer a request.
        val isOneKey = found.singleOrNull()?.let { it.ruleId != ComposerSecretScanner.SCAN_FAILED } == true
        val open = if (mayFillRequest && isOneKey) openRequestFor(threadKey) else null
        if (open != null) {
            open.fill(SecretRequestDraft.FIELD_SECRET, found.single().value)
            return ComposerPasteRoute.FilledRequest(open.key.requestId, withoutSecrets(text, found))
        }
        val secrets = thread(threadKey)
        val names = found.mapNotNull { secret ->
            val known = secrets.values.entries.firstOrNull { (_, value) -> value.contentEquals(secret.value.toCharArray()) }?.key
            if (known != null) updateChips(threadKey) { if (it.id == known) it.copy(sent = false) else it }
            secrets.chips.value.firstOrNull { it.id == known }?.name ?: run {
                val taken = secrets.chips.value.mapTo(HashSet()) { it.name }
                // A name that is refused must not send the key back into the message. Without the shared core no name is accepted,
                // and the key is dropped.
                (add(threadKey, ComposerSecretScanner.uniqueName(secret.name, taken), secret.value, secured = false)
                    ?: add(threadKey, ComposerSecretScanner.uniqueName("API_KEY", taken), secret.value, secured = false))
                    ?.name
            }
        }
        return ComposerPasteRoute.HeldAsChips(withoutSecrets(text, found), names)
    }

    private fun openRequestFor(threadKey: String): SecretRequestDraft? = drafts.values.lastOrNull { held ->
        held.draft.key.threadKey == threadKey && held.draft.kind == InboxSecretKind.SECRET && held.draft.providerId.isEmpty() &&
            !held.draft.hasValue && !held.draft.busy && held.openCards.any { it() }
    }?.draft

    private fun thread(threadKey: String): ThreadSecrets =
        threads.getOrPut(threadKey) { ThreadSecrets().also { updateRetention(it.retention) } }

    private fun updateChips(threadKey: String, change: (PendingComposerSecretChip) -> PendingComposerSecretChip) {
        val chips = threads[threadKey]?.chips ?: return
        chips.value = chips.value.map(change)
    }

    private fun wipe(secrets: ThreadSecrets) {
        secrets.values.values.forEach { it.fill('\u0000') }
        secrets.values.clear()
        secrets.chips.value = emptyList()
        secrets.entry.clear()
    }

    override fun toString() = "PendingComposerSecretsStore([redacted])"

    companion object {
        /** The app's store. The first use starts following the app's visibility. */
        val shared: PendingComposerSecretsStore get() = sharedStore.value

        /** Null while no secret surface has been on screen, so nothing can be waiting. */
        val sharedIfUsed: PendingComposerSecretsStore? get() = if (sharedStore.isInitialized()) sharedStore.value else null

        private val sharedStore = lazy {
            val handler = Handler(Looper.getMainLooper())
            PendingComposerSecretsStore(SystemClock::elapsedRealtime) { delay, action -> handler.postDelayed(action, delay) }.also { store ->
                val follow = Runnable {
                    ProcessLifecycleOwner.get().lifecycle.addObserver(
                        LifecycleEventObserver { _, event ->
                            if (event == Lifecycle.Event.ON_START) store.onAppVisible(true)
                            if (event == Lifecycle.Event.ON_STOP) store.onAppVisible(false)
                        },
                    )
                }
                // The lifecycle throws on any other thread.
                if (Looper.myLooper() == Looper.getMainLooper()) follow.run() else handler.post(follow)
            }
        }
    }
}

val LocalPendingSecretsStore = staticCompositionLocalOf { PendingComposerSecretsStore.shared }

/** [text] without the keys, their `NAME=` prefixes and the lines that held nothing else. */
internal fun withoutSecrets(text: String, secrets: List<DetectedSecret>): String {
    val out = StringBuilder()
    var cursor = 0
    for (secret in secrets) {
        val lineStart = text.lastIndexOf('\n', (secret.start - 1).coerceAtLeast(0)).let { if (secret.start == 0) 0 else it + 1 }
        val before = text.substring(maxOf(cursor, lineStart), secret.start)
        val assignment = ASSIGNMENT_PREFIX.find(before)
        out.append(text, cursor, if (assignment == null) secret.start else secret.start - assignment.value.length)
        cursor = secret.end
        if (assignment != null && cursor < text.length && text[cursor] in "\"'") cursor++
        val lineIsEmpty = out.isEmpty() || out.last() == '\n'
        if (lineIsEmpty && cursor < text.length && text[cursor] == '\r') cursor++
        if (lineIsEmpty && cursor < text.length && text[cursor] == '\n') cursor++
        if ((lineIsEmpty || out.last() == ' ') && cursor < text.length && text[cursor] == ' ') cursor++
    }
    out.append(text, cursor, text.length)
    return if (out.isBlank()) "" else out.toString()
}

private val ASSIGNMENT_PREFIX = Regex("""(?:export[ \t]+)?[A-Za-z_][A-Za-z0-9_]{0,63}[ \t]*=[ \t]*["']?$""")
