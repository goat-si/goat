package si.goat.mobile.features.bots.chat

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.threads.InlineAskPayload
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.asRequest
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.shownAnswer

/** What the bot chat says about a question that ended. */
sealed interface GoatBotDecisionNote {
    /** [words] are the answers and an agent's reason. Empty when the note names none. */
    data class Answered(val words: String) : GoatBotDecisionNote
    data object Closed : GoatBotDecisionNote
}

/**
 * Reads the note the computer writes for the bot when a question ends (goat2-host-ports bot/asks.rs, delivery_text). It is a message to the
 * agent, so the chat shows what it says and never the note itself (packages/goat2-client/src/botInputNotice.ts).
 */
internal object GoatBotDecisionNotes {
    private val ANSWERED = Regex("""^Decision answered: [\s\S]*?\nDecision id: ((?:decision|pending):[^\n]+)\nAnswer:([\s\S]*?)\nAnswered by: ([^\n]+)\z""")
    /** Older notes have fewer lines. */
    private val ANSWERED_SHORT = Regex("""^Decision answered: [\s\S]*?\nAnswer:([\s\S]*?)(?:\nAnswered by: [^\n]+)?\z""")
    private val CLOSED = Regex("""^Decision (?:expired|withdrawn): [\s\S]*?\nDecision id: ([^\n]+)""")
    private val INTERNAL = Regex("""Decision id:|Answered by:|\[GOAT:|</?goat_skill\b""", RegexOption.IGNORE_CASE)
    private val LISTED_QUESTION = Regex("""^- .*?:\s+""")
    private const val THE_PERSON = "the person"
    private const val NOTE = "\n- note: "
    private const val NO_ANSWER = "(no answer)"

    /** [answers] are in the order of the questions. */
    private class Told(val answers: List<String>, val reason: String?)

    /** The line for a note, or null when the card of its question in [asks] already says all of it. */
    fun entryOf(id: String, text: String, createdAtMillis: Long, asks: List<InlineAskPayload> = emptyList()): GoatBotEntry.Event? {
        val note = noteOf(text, asks) ?: return null
        return GoatBotEntry.Event(id, (note as? GoatBotDecisionNote.Answered)?.words.orEmpty(), createdAtMillis, decision = note)
    }

    private fun noteOf(text: String, asks: List<InlineAskPayload>): GoatBotDecisionNote? {
        val trimmed = text.trim().replace("\r\n", "\n")
        val note = if (trimmed.startsWith("Decision ")) trimmed else ThreadInternalDeliveryClassifier.stripEnvelope(trimmed).body.trim()
        fun askOf(itemId: String) = asks.firstOrNull { itemId.trim().endsWith(":" + it.askId) }
        CLOSED.find(note)?.let { return if (askOf(it.groupValues[1])?.isWithdrawn == true) null else GoatBotDecisionNote.Closed }

        val full = ANSWERED.find(note) ?: return GoatBotDecisionNote.Answered(line(told(ANSWERED_SHORT.find(note)?.groupValues?.get(1).orEmpty(), byAgent = true), null, byAgent = true))
        val (itemId, answer, by) = full.destructured
        val byAgent = by.trim() != THE_PERSON
        val ask = askOf(itemId)
        val told = ask?.let { told(answer, it.asRequest().questions, byAgent) } ?: told(answer, byAgent)
        if (ask != null && told.reason == null && ask.shows(told)) return null
        return GoatBotDecisionNote.Answered(line(told, ask, byAgent))
    }

    /** One answer in words, or a line with the question in front for each. Only an agent adds a reason. */
    private fun told(answer: String, byAgent: Boolean): Told {
        val reasonAt = if (byAgent) answer.lastIndexOf(NOTE) else -1
        val words = if (reasonAt >= 0) answer.substring(0, reasonAt) else answer
        val isListed = words.startsWith("\n")
        val lines = words.split("\n").map { if (isListed) it.trim().replace(LISTED_QUESTION, "") else it.trim() }
        return Told(lines, if (reasonAt >= 0) answer.substring(reasonAt + NOTE.length) else null)
    }

    /** The same with the questions known, so words with a colon or several lines stay whole. Null when the note asks something else. */
    private fun told(answer: String, questions: List<UserInputQuestion>, byAgent: Boolean): Told? {
        if (!answer.startsWith("\n")) return if (byAgent) null else Told(listOf(answer.trim()), null)
        val starts = ArrayList<IntRange>()
        for (question in questions) {
            val mark = "\n- " + question.question + ": "
            val at = answer.indexOf(mark, starts.lastOrNull()?.last?.plus(1) ?: 0).takeIf { it >= 0 } ?: return null
            starts.add(at until at + mark.length)
        }
        val last = starts.lastOrNull() ?: return null
        val reasonAt = if (byAgent) answer.lastIndexOf(NOTE).takeIf { it > last.last } else null
        val answers = starts.mapIndexed { i, mark -> answer.substring(mark.last + 1, starts.getOrNull(i + 1)?.first ?: reasonAt ?: answer.length) }
        return Told(answers, reasonAt?.let { answer.substring(it + NOTE.length) })
    }

    private fun InlineAskPayload.shows(told: Told): Boolean {
        val here = shownAnswer()?.text ?: return false
        val there = copy(selectedAnswer = told.answers.filter { it != NO_ANSWER }.joinToString(", "), isWithdrawn = false).shownAnswer()?.text ?: return false
        return here.replace(SPACES, " ").trim() == there.replace(SPACES, " ").trim()
    }

    /** The log has the value of an option. The person knows its label. */
    private fun InlineAskPayload.label(answer: String, index: Int): String {
        val question = questions.getOrNull(index)
        val one = if (question == null) this else copy(questions = listOf(question), options = question.options.map { it.label })
        return one.copy(selectedAnswer = answer, isWithdrawn = false).shownAnswer()?.text ?: answer
    }

    private fun line(told: Told, ask: InlineAskPayload?, byAgent: Boolean): String {
        val answers = told.answers.mapIndexed { index, answer -> if (ask == null || answer == NO_ANSWER) answer else ask.label(answer, index) }
        val words = (answers.filter { it != NO_ANSWER } + listOfNotNull(told.reason))
            .flatMap { it.split("\n") }.map { it.replace(SPACES, " ").trim() }.filter(String::isNotEmpty).joinToString(" · ")
        // What an agent passes on can hold a note of its own. Words of the person are never dropped.
        return if (byAgent && INTERNAL.containsMatchIn(words)) "" else words
    }

    private val SPACES = Regex("""\s+""")
}

@Composable
internal fun GoatBotDecisionNoteRow(note: GoatBotDecisionNote) {
    GoatBotEventRow(
        when (note) {
            GoatBotDecisionNote.Closed -> stringResource(R.string.b34_decision_closed)
            is GoatBotDecisionNote.Answered ->
                if (note.words.isEmpty()) stringResource(R.string.b34_decision_answered) else stringResource(R.string.b34_decision_answered_words, note.words)
        },
    )
}
