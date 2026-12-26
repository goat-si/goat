package si.goat.mobile.features.threads

import androidx.annotation.StringRes
import si.goat.mobile.R

/** How a question ended that nobody answered. The bot chat and the thread show the same word. */
enum class QuestionClosing(@StringRes val word: Int) {
    /** Nobody answered in time. */
    EXPIRED(R.string.b23_page_expired),
    /** The one that asked took it back. */
    WITHDRAWN(R.string.b23_page_withdrawn),
    /** The person closed it without an answer. */
    DISMISSED(R.string.b34_question_dismissed),
    DECLINED(R.string.b34_question_declined),
    /** The computer closed it, or this app does not know the outcome. */
    CLOSED(R.string.b34_decision_closed);

    companion object {
        private val ANSWERS = setOf("", "answered", "decided", "saved", "resend", "dropped")

        /** [outcome] is the one of `request.resolved`. Null when it is an answer. */
        fun of(outcome: String, text: String): QuestionClosing? = when (outcome.trim().lowercase()) {
            in ANSWERS -> null
            "expired" -> EXPIRED
            "withdrawn" -> WITHDRAWN
            // A person sends no text with it. The computer writes why, for example "the run ended".
            "cancel", "cancelled", "dismissed" -> if (text.isBlank()) DISMISSED else CLOSED
            "decline", "declined", "denied" -> DECLINED
            else -> CLOSED
        }
    }
}
