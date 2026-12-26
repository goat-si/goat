package si.goat.mobile.features.bots

import android.content.res.Resources
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

/**
 * A message the computer would not take because the Hub that runs the bots cannot write for them right now: the host's
 * brain fence (code `failed_precondition`, reason `brain_fenced`, goat2-host-core core/actor/bot_write.rs). The client core
 * passes on only the code and the host's sentence (goat2-client-ffi ingest/parser.rs extract_rpc_error_details), so the
 * sentence tells this refusal from the others. The person reads what happened and what to do in their language; other
 * refusals keep the host's own words.
 */
internal object LiveGoatBotHostRefusals {
    enum class Kind { MOVING, UNREACHABLE, LOCKED, BUSY }

    /** Null for a refusal that is not the Hub's. A code other than the fence's says it is something else. */
    fun kind(errorCode: String?, message: String): Kind? {
        val code = errorCode?.trim()?.lowercase(Locale.ROOT)?.takeIf { it.isNotEmpty() }
        if (code != null && code !in CODES) return null
        val text = message.trim().lowercase(Locale.ROOT)
        if (code != "brain_fenced" && FENCE_WORDS.none { it in text }) return null
        return when {
            MOVING_WORDS.any { it in text } -> Kind.MOVING
            UNREACHABLE_WORDS.any { it in text } -> Kind.UNREACHABLE
            LOCKED_WORDS.any { it in text } -> Kind.LOCKED
            else -> Kind.BUSY
        }
    }

    /** What the person reads for [kind], from [resources] when the app has them. */
    fun text(kind: Kind, resources: Resources? = LiveSettingsSuiteRuntimeBindings.appContext?.resources): String {
        val (id, english) = when (kind) {
            Kind.MOVING -> R.string.b35_bot_send_hub_moving to "Your bots are moving to another main computer, so this message wasn't sent. Try again when the move ends."
            Kind.UNREACHABLE -> R.string.b35_bot_send_hub_unreachable to "The computer you're connected to can't reach the main computer, so this message wasn't sent. Check the connection and try again."
            Kind.LOCKED -> R.string.b35_bot_send_hub_locked to "The main computer is locked until the computer you're connected to finishes joining it, so this message wasn't sent. Keep your computers online and try again."
            Kind.BUSY -> R.string.b35_bot_send_hub_busy to "The main computer couldn't take this message right now, so it wasn't sent. Check the connection and try again."
        }
        return resources?.let { runCatching { it.getString(id) }.getOrNull() } ?: english
    }

    /** The failure a send ends with: the person's words for a Hub refusal, the host's own for any other. */
    fun failure(failure: CoreValueResult.Failure, resources: Resources? = LiveSettingsSuiteRuntimeBindings.appContext?.resources): M4CResult.Failure {
        val kind = kind(failure.errorCode, failure.message)
            ?: return M4CResult.Failure(if (failure.isUnavailable) M4CServiceError.Offline(failure.message) else M4CServiceError.ValidationFailed(failure.message))
        val text = text(kind, resources)
        return M4CResult.Failure(if (failure.isUnavailable) M4CServiceError.Offline(text) else M4CServiceError.ValidationFailed(text))
    }

    /**
     * The fence's code and reason, and those of a Hub that is moving or locked: reason `not_available`, which goes on the wire as
     * code `unavailable` (goat2-host-api api/commands.rs). The Hub's words are still needed, so other such errors stay as they are.
     */
    private val CODES = setOf("failed_precondition", "brain_fenced", "not_available", "unavailable")

    /** The Hub's sentences (bot_write.rs, bot/runtime.rs) and the older fence refusals (goat2-host-ports bot/brain_fence.rs). */
    private val FENCE_WORDS = listOf(
        "brain_fenced", "the hub is moving", "the hub is unavailable", "the hub is locked", "the hub could not accept",
        "hub write", "hub writes are frozen", "hub owner fence", "fleet hub is unavailable", "pool's brain", "pool brain",
        "brain lease", "brain permit", "answers for the pool's main bot", "bot turn is no longer active",
    )
    private val MOVING_WORDS = listOf("moving to another computer", "transfer")
    private val UNREACHABLE_WORDS = listOf("unavailable", "not connected", "disconnected", "unreachable")
    private val LOCKED_WORDS = listOf("locked", "frozen", "joining")
}
