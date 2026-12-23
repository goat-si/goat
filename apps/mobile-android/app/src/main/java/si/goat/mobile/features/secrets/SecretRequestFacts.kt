package si.goat.mobile.features.secrets

import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.features.inbox.InboxSecretKind

/** What the `request.opened` line of a thread says about one secret request. It never holds a value. */
data class SecretRequestFacts(
    val kind: InboxSecretKind,
    val placeholder: String?,
    val delivery: String?,
    val context: SecretVaultContext,
)

/**
 * Secret requests as the thread log describes them, by request id. The card comes from the inbox, and an inbox item says neither
 * what kind of secret is asked for nor which site it is for. Safe to call from any thread.
 */
object SecretRequestFactsStore {
    /** Far more than can be open at once: a request that loses its facts would lose its address too. */
    internal const val MAX_REQUESTS = 512

    /** A page preview can be large. */
    internal const val MAX_PREVIEWS = 8

    private val _facts = MutableStateFlow<Map<String, SecretRequestFacts>>(emptyMap())
    val facts: StateFlow<Map<String, SecretRequestFacts>> = _facts.asStateFlow()

    fun remember(requestId: String, secret: JSONObject?) {
        if (secret == null || requestId.isBlank()) return
        fun text(name: String) = (secret.opt(name) as? String)?.trim()?.takeIf { it.isNotEmpty() }
        val parsed = SecretRequestFacts(
            kind = when (text("kind")?.lowercase(Locale.ROOT)) {
                "login" -> InboxSecretKind.LOGIN
                "card" -> InboxSecretKind.CARD
                else -> InboxSecretKind.SECRET
            },
            placeholder = text("placeholder"),
            delivery = text("delivery"),
            context = parseSecretVaultContext(secret),
        )
        _facts.update { known ->
            val before = known[requestId]
            if (before != null && before.describesSameRequestAs(parsed)) return@update known
            val next = LinkedHashMap(known)
            // The line of a request never changes. A second, different one comes from somewhere else, so neither can be trusted.
            next[requestId] = before?.copy(context = before.context.copy(canonicalOrigin = null, originRejected = true, choices = emptyList())) ?: parsed
            while (next.size > MAX_REQUESTS) next.remove(next.keys.first())
            next.entries.filter { it.value.context.previewImageDataUrl != null }.dropLast(MAX_PREVIEWS)
                .forEach { it.setValue(it.value.copy(context = it.value.context.copy(previewImageDataUrl = null))) }
            next
        }
    }

    private fun SecretRequestFacts.describesSameRequestAs(other: SecretRequestFacts) =
        context.originRejected && !other.context.originRejected && other.kind == kind ||
            kind == other.kind && context.canonicalOrigin == other.context.canonicalOrigin &&
            context.originRejected == other.context.originRejected && context.choices == other.context.choices

    fun of(requestId: String): SecretRequestFacts? = facts.value[requestId]

    internal fun clearForTests() {
        _facts.value = emptyMap()
    }
}
