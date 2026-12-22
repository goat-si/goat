package si.goat.mobile.features.threads.detail

import androidx.annotation.StringRes
import java.util.Locale
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import si.goat.mobile.R
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.attach.ComposerAttachText

/** What the thread screen tells the person. [english] stands in where no resources exist, as in plain JVM tests. */
internal enum class ThreadNotice(@StringRes val id: Int, val english: String) {
    GENERIC(R.string.b23t_notice_generic, "Something went wrong. Try again."),
    LOAD_FAILED(R.string.b23t_notice_load_failed, "Could not load the thread. Try again."),
    LOAD_TIMEOUT(R.string.b23t_notice_load_timeout, "Timed out waiting for thread snapshot."),
    THREAD_GONE(R.string.b23t_notice_thread_gone, "Thread is no longer available."),
    SEND_FAILED(R.string.b23t_notice_send_failed, "Could not send the message. Your draft is still here."),
    QUEUED(R.string.b23t_notice_queued, "Message queued. It is sent as soon as the computer answers."),
    SIDE_CHAT_FILES(R.string.b23t_notice_side_chat_files, "Remove attachments before starting a side chat with /%1\$s."),
    SIDE_CHAT_UNSUPPORTED(R.string.b23t_notice_side_chat_unsupported, "Side chat is not supported on this host."),
    SIDE_CHAT_FAILED(R.string.b23t_notice_side_chat_failed, "Could not open the side chat. Your draft is still here."),
    FEEDBACK_OFFLINE(R.string.b23t_notice_feedback_offline, "Connect to a host before submitting feedback."),
    FEEDBACK_FAILED(R.string.b23t_notice_feedback_failed, "Could not send the feedback."),
    USAGE_FAILED(R.string.b23t_notice_usage_failed, "Could not load the usage summary."),
    MODEL_FAILED(R.string.b23t_notice_model_failed, "Could not change the model."),
    FORK_FAILED(R.string.b23t_notice_fork_failed, "Could not fork the thread."),
    CLEAR_FAILED(R.string.b23t_notice_clear_failed, "Could not clear the session."),
    STOP_FAILED(R.string.b23t_notice_stop_failed, "Could not stop the run."),
    STOP_UNRESPONSIVE(R.string.b23t_notice_stop_unresponsive, "Run is not responding to Stop."),
    STOP_UNRESPONSIVE_FORCE(R.string.b23t_notice_stop_unresponsive_force, "Run is not responding to Stop. Tap Force stop to terminate."),
    FORCE_STOP_REQUESTED(R.string.b23t_notice_force_stop_requested, "Force stop requested."),
    FORCE_STOP_FAILED(R.string.b23t_notice_force_stop_failed, "Could not force stop the run."),
    RETRY_FAILED(R.string.b23t_notice_retry_failed, "Could not retry the queued message."),
    CANCEL_FAILED(R.string.b23t_notice_cancel_failed, "Could not cancel the queued message."),
    EDIT_FAILED(R.string.b23t_notice_edit_failed, "Could not edit the queued message."),
    EDIT_FILES(R.string.b23t_notice_edit_files, "Remove attachments from the composer before editing this message."),
    UNREAD_FAILED(R.string.b23t_notice_unread_failed, "Could not clear the unread count."),
}

/** For a view model without Android resources. Only the notices have a text there. */
internal fun composerTextWithoutResources(text: ComposerAttachText): String = when (text) {
    is ComposerAttachText.Raw -> text.text
    is ComposerAttachText.Res -> ThreadNotice.entries.firstOrNull { it.id == text.id }
        ?.let { String.format(Locale.US, it.english, *text.args.toTypedArray()) }
        ?: error("ThreadViewModel requires resolveComposerText to format resource ${text.id}")
    is ComposerAttachText.Joined -> error("ThreadViewModel requires resolveComposerText to format joined resource text")
}

/** Keeps the names of exception classes out of what the person reads. They say nothing to them, and the log has them. */
internal object ThreadNoticeText {
    private const val CLASS = """(?:[A-Za-z_$][\w$]*\.)*[A-Z][\w$]*(?:Exception|Error)\b(?!\.[a-z])"""
    private val IN_BRACKETS = Regex("""\s*\((?:$CLASS(?::[^)]*)?|Error)\)""")
    private val ANYWHERE = Regex("""(?<![\w$.])$CLASS""")

    /** [message] without a class name in brackets, or [fallback] when the message is itself an exception's text. */
    fun clean(message: String, fallback: () -> String): String {
        if ("Exception" !in message && "Error" !in message) return message
        val rest = IN_BRACKETS.replace(message, "")
        return if (rest.isBlank() || ANYWHERE.containsMatchIn(rest)) fallback() else rest
    }
}

/**
 * Returns once the message no longer waits: the computer accepted it, the person took it back, or the computer refused it.
 * A refused message keeps its own row with the reason and Retry.
 */
internal suspend fun StateFlow<ThreadDetailSnapshot?>.awaitOutboxSettled(outboxId: String) {
    first { thread ->
        thread != null && thread.outbox.none { it.id == outboxId && it.status != OutboxStatus.FAILED }
    }
}
