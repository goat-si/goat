package si.goat.mobile.core.push

import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.os.Build
import java.text.BreakIterator
import si.goat.mobile.R
import si.goat.mobile.core.auth.NotificationPrivacyMode

/**
 * What an alert is about, the same for the live connection and a sealed push. Swift has the same rules
 * (PhoneAlertPresentation.swift); both read crates/goat2-contracts/tests/fixtures/phone_alert_content_v1.json.
 */
internal data class PhoneAlertFacts(
    val kind: String,
    val title: String? = null,
    val subtitle: String? = null,
    val body: String? = null,
    /** The kind of request, or why a run ended. */
    val detail: String? = null,
    /** The body is not the whole request. */
    val bodyCut: Boolean = false,
    val hasRequest: Boolean = false,
    /** The conversation's name as this phone knows it, for a computer that does not send one. */
    val localTitle: String? = null,
)

internal enum class PhoneAlertAction { REPLY, APPROVE, DENY }

internal data class PhoneAlertPresentation(
    val title: String,
    val subtitle: String?,
    val body: String,
    /** Someone waits for an answer, so it always makes a sound. */
    val isRequest: Boolean,
    val actions: List<PhoneAlertAction>,
) {
    companion object {
        /** What an older computer sends in place of the text when its owner hides previews. */
        private const val OLDER_HIDDEN_BODY = "New update from GOAT"
        private const val MAX_BODY_BYTES = 240
        private val REQUEST_DETAILS = setOf("approval", "question", "decision", "signin", "secret")
        private val CAUSES = setOf("usage_limit", "auth", "network", "crashed", "stalled")

        fun make(facts: PhoneAlertFacts, privacy: NotificationPrivacyMode, words: (String) -> String): PhoneAlertPresentation {
            val isRequest = facts.kind == "needs_you"
            val replyOnly = if (facts.kind == "bot_reply") listOf(PhoneAlertAction.REPLY) else emptyList()
            val hiddenBody = words(hiddenKey(facts.kind))
            val (text, shortened) = clean(facts.body)
            val title = facts.title.nonEmpty()
            // The computer's owner hides previews: no words came, or the older sentence for it.
            val hiddenByHost = title == null && (text == null || text == OLDER_HIDDEN_BODY)
            if (privacy != NotificationPrivacyMode.FULL || hiddenByHost) {
                return PhoneAlertPresentation("GOAT", null, hiddenBody, isRequest, replyOnly)
            }
            val detail = facts.detail.orEmpty()
            // A request says what kind it is, whatever chat it is in.
            val subtitle = when {
                isRequest -> words("status_" + if (detail in REQUEST_DETAILS) detail else "needs_you")
                facts.subtitle.nonEmpty() != null -> facts.subtitle.nonEmpty()
                facts.kind == "turn_failed" -> words(if (detail == "stalled") "status_stalled" else "status_failed")
                else -> null
            }
            val body = when (facts.kind) {
                "turn_failed" -> if (detail in CAUSES) words("cause_$detail") else text ?: words("cause_crashed")
                "turn_completed" -> text ?: words("finished_fallback")
                else -> text ?: hiddenBody
            }
            // Only a request that is on screen as a whole can be answered from the alert.
            val whole = isRequest && facts.hasRequest && text != null && !facts.bodyCut && !shortened
            val actions = when {
                whole && detail == "approval" -> listOf(PhoneAlertAction.APPROVE, PhoneAlertAction.DENY)
                whole && detail == "question" -> listOf(PhoneAlertAction.REPLY)
                else -> replyOnly
            }
            return PhoneAlertPresentation(title ?: facts.localTitle.nonEmpty() ?: "GOAT", subtitle, body, isRequest, actions)
        }

        fun hiddenKey(kind: String): String = when (kind) {
            "needs_you" -> "hidden_request"
            "bot_reply" -> "hidden_reply"
            "turn_completed" -> "hidden_finished"
            "turn_failed" -> "hidden_failed"
            else -> "hidden_unopened"
        }

        /**
         * The computer already chose and cleaned the words. Only control characters and too much text go, and either
         * means the text is not what was sent.
         */
        fun clean(raw: String?): Pair<String?, Boolean> {
            if (raw == null) return null to false
            val out = raw.map { if (it != '\n' && it.isISOControl()) ' ' else it }.joinToString("")
            var changed = out != raw
            var text = out.trim()
            if (text.utf8Size() > MAX_BODY_BYTES) {
                changed = true
                val characters = BreakIterator.getCharacterInstance().apply { setText(text) }
                var end = characters.last()
                while (text.substring(0, end).utf8Size() > MAX_BODY_BYTES - 3) end = characters.previous()
                text = text.substring(0, end) + "…"
            }
            return text.nonEmpty() to changed
        }

        private fun String.utf8Size() = toByteArray(Charsets.UTF_8).size
        private fun String?.nonEmpty(): String? = this?.trim()?.takeIf { it.isNotEmpty() }
    }
}

/** The words of an alert in the phone's language. */
internal fun Context.phoneAlertWord(key: String): String = getString(
    when (key) {
        "status_approval" -> R.string.phone_alert_status_approval
        "status_question" -> R.string.phone_alert_status_question
        "status_decision" -> R.string.phone_alert_status_decision
        "status_signin" -> R.string.phone_alert_status_signin
        "status_secret" -> R.string.phone_alert_status_secret
        "status_needs_you" -> R.string.phone_alert_status_needs_you
        "status_failed" -> R.string.phone_alert_status_failed
        "status_stalled" -> R.string.phone_alert_status_stalled
        "cause_usage_limit" -> R.string.phone_alert_cause_usage_limit
        "cause_auth" -> R.string.phone_alert_cause_auth
        "cause_network" -> R.string.phone_alert_cause_network
        "cause_crashed" -> R.string.phone_alert_cause_crashed
        "cause_stalled" -> R.string.phone_alert_cause_stalled
        "finished_fallback" -> R.string.phone_alert_finished_fallback
        "hidden_finished" -> R.string.phone_alert_hidden_finished
        "hidden_reply" -> R.string.phone_alert_hidden_reply
        "hidden_request" -> R.string.phone_alert_hidden_request
        "hidden_failed" -> R.string.phone_alert_hidden_failed
        "hidden_unopened" -> R.string.phone_alert_hidden_unopened
        else -> error("no phone alert word $key")
    },
)

/** The events this phone has shown. A later copy of one stays quiet, also after a swipe or a restart. */
internal object PhoneAlertShown {
    private const val KEY = "shown_events"
    private const val LIMIT = 256

    private fun store(context: Context) = context.applicationContext.getSharedPreferences("phone_alerts", Context.MODE_PRIVATE)
    private fun read(context: Context) = store(context).getString(KEY, null).orEmpty().split('\n').filter(String::isNotEmpty)

    @Synchronized
    fun contains(context: Context, event: String): Boolean = event in read(context)

    @Synchronized
    fun add(context: Context, event: String) =
        store(context).edit().putString(KEY, (read(context) - event + event).takeLast(LIMIT).joinToString("\n")).apply()
}

/** From the third result or reply within a minute an alert makes no sound. It still appears. */
internal object PhoneAlertBurst {
    private const val KEY = "recent_updates"
    private const val WINDOW_MS = 60_000L

    @Synchronized
    fun isQuiet(context: Context, nowMs: Long = System.currentTimeMillis()): Boolean {
        val store = context.applicationContext.getSharedPreferences("phone_alerts", Context.MODE_PRIVATE)
        val recent = store.getString(KEY, null).orEmpty().split(',').mapNotNull(String::toLongOrNull)
            .filter { it <= nowMs && nowMs - it < WINDOW_MS }
        store.edit().putString(KEY, (recent + nowMs).takeLast(8).joinToString(",")).apply()
        return recent.size >= 2
    }
}

/** The two stacks alerts are kept in, each with a summary of its newest five from the second alert on. */
internal object PhoneAlertGroups {
    const val UPDATES = "goat.updates"
    const val ASKS = "goat.asks"
    private const val LINES = 5

    fun of(isRequest: Boolean): String = if (isRequest) ASKS else UPDATES

    fun isSummary(notification: Notification): Boolean = notification.flags and Notification.FLAG_GROUP_SUMMARY != 0

    /** Brings the summaries in line with the alerts that are left. */
    fun refresh(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        for (group in listOf(UPDATES, ASKS)) {
            val shown = manager.activeNotifications.filter { it.notification.group == group }
            val alerts = shown.filterNot { isSummary(it.notification) }.sortedByDescending { it.notification.`when` }
            val hasSummary = shown.size > alerts.size
            if (alerts.isEmpty()) {
                if (hasSummary) manager.cancel(group, 0)
                continue
            }
            // Android removes a stack with its summary, so an existing one stays until the last alert has gone.
            if (alerts.size < 2 && !hasSummary) continue
            val channel = alerts.first().notification
            @Suppress("DEPRECATION")
            fun builder() = (if (Build.VERSION.SDK_INT >= 26) Notification.Builder(context, channel.channelId) else Notification.Builder(context))
                .setSmallIcon(R.drawable.ic_goat_bots).setContentTitle("GOAT")
            val style = Notification.InboxStyle()
            alerts.take(LINES).forEach { alert ->
                val extras = alert.notification.extras
                style.addLine("${extras.getCharSequence(Notification.EXTRA_TITLE)}  ${extras.getCharSequence(Notification.EXTRA_TEXT)}")
            }
            val hidden = context.phoneAlertWord(if (group == ASKS) "hidden_request" else "hidden_unopened")
            val summary = builder().setContentText(alerts.first().notification.extras.getCharSequence(Notification.EXTRA_TEXT))
                .setStyle(style).setGroup(group).setGroupSummary(true).setAutoCancel(true)
                .setVisibility(Notification.VISIBILITY_PRIVATE).setPublicVersion(builder().setContentText(hidden).build())
            if (Build.VERSION.SDK_INT >= 26) summary.setGroupAlertBehavior(Notification.GROUP_ALERT_CHILDREN)
            try {
                manager.notify(group, 0, summary.build())
            } catch (_: SecurityException) {
                // The permission was taken back.
            }
        }
    }
}
