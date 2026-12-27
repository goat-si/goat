package si.goat.mobile.core.rpc

import android.content.Context
import android.content.SharedPreferences
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult

/** How a quote leaves this phone: as the field of its own, or written above the words for a computer that does not know the field. */
internal enum class QuoteForm { FIELD, TEXT }

/**
 * The form each saved message was sent in. The computer compares a repeated request with the first one, so every try of one message has
 * to look the same, also after the computer was updated in between or Android ended the app. The outbox cannot change a message it
 * holds, so the choice is kept here, by request id.
 */
internal class QuoteSendForms(
    /** Whether a computer reads the field. Null while it has not said so on this connection; `isLast` asks for an answer from what it did say. */
    private val readsQuotes: (environmentId: String, isLast: Boolean) -> Boolean?,
    private val waitMs: Long = 3_000L,
) {
    private val forms = ConcurrentHashMap<String, QuoteForm>()
    @Volatile private var saved: SharedPreferences? = null

    fun attach(context: Context) {
        val file = context.applicationContext.getSharedPreferences(FILE, Context.MODE_PRIVATE)
        file.all.forEach { (requestId, name) -> QuoteForm.entries.firstOrNull { it.name == name }?.let { forms.putIfAbsent(requestId, it) } }
        saved = file
    }

    fun formOf(requestId: String): QuoteForm? = forms[requestId]

    /** Written to disk before the message leaves. */
    private fun keep(requestId: String, form: QuoteForm): QuoteForm {
        forms[requestId] = form
        saved?.edit()?.putString(requestId, form.name)?.commit()
        return form
    }

    /** The message is delivered or gone. */
    fun forget(requestId: String) {
        if (forms.remove(requestId) != null) saved?.edit()?.remove(requestId)?.apply()
    }

    /** Drops the choices of messages the person discarded, once there are many. [requestIds] are the ones the outbox holds. */
    fun prune(requestIds: () -> Set<String>) {
        if (forms.size <= MAX_KEPT || OutboxReadMemory.lastReadFailed) return
        val held = requestIds()
        forms.keys.filterNot { it in held }.forEach(::forget)
    }

    private suspend fun choose(requestId: String, environmentId: String): QuoteForm? {
        forms[requestId]?.let { return it }
        val reads = withTimeoutOrNull(waitMs) {
            var answer = readsQuotes(environmentId, false)
            while (answer == null) {
                delay(POLL_MS)
                answer = readsQuotes(environmentId, false)
            }
            answer
        } ?: readsQuotes(environmentId, true) ?: return null
        return keep(requestId, if (reads) QuoteForm.FIELD else QuoteForm.TEXT)
    }

    /** Sends [params] with [call], and its quote in the form this message has. A message without a quote goes out as it is. */
    suspend fun send(
        requestId: String, environmentId: String, params: JSONObject, call: suspend (JSONObject) -> CoreValueResult<String>,
    ): CoreValueResult<String> {
        if (!params.has(QuotedReplies.FIELD)) return call(params)
        val form = choose(requestId, environmentId) ?: return CoreValueResult.Failure(NOT_KNOWN, isUnavailable = true)
        var result = call(inForm(params, form))
        // The computer refused to read the frame, so it wrote nothing. The message changes to the other form once.
        if (form == QuoteForm.FIELD && (result as? CoreValueResult.Failure)?.errorCode == BAD_FRAME) {
            result = call(inForm(params, keep(requestId, QuoteForm.TEXT)))
        }
        return result
    }

    private fun inForm(params: JSONObject, form: QuoteForm): JSONObject {
        if (form == QuoteForm.FIELD) return params
        val quote = QuotedReplies.of(params)
        return JSONObject(params.toString()).apply {
            remove(QuotedReplies.FIELD)
            put("text", QuotedReplies.written(quote, params.optString("text")))
        }
    }

    companion object {
        const val CAPABILITY = "quoted_reply/1"
        private const val FILE = "goat2_quote_forms_v1"
        private const val BAD_FRAME = "bad_frame"
        private const val POLL_MS = 50L
        private const val MAX_KEPT = 200
        private const val NOT_KNOWN = "This computer has not said yet how it reads quotes."
    }
}
