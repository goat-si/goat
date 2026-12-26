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
    private val ANSWERED = Regex("""^Decision answered: [\s\S]*?\nDecision id: ([^\n]+)\nAnswer:([\s\S]*?)\nAnswered by: ([^\n]+)\z""")
    private val CLOSED = Regex("""^Decision (?:expired|withdrawn): [\s\S]*?\nDecision id: ([^\n]+)""")
    private val ID_LINE = Regex("""\nDecision id: ([^\n]+)""")
    private val BY_LINE = Regex("""^Answered by: (the person|agent(?::\S+)?)$""")
    /** A note that an agent passes on in its answer. */
    private val INNER_ID = Regex("""^Decision id: (?:decision|pending):\S+$""", RegexOption.MULTILINE)
    private val INNER_LINES = Regex("""^(?:Decision (?:answered|expired|withdrawn): .*|Decision id: (?:decision|pending):\S+|Answered by: (?:the person|agent(?::\S+)?))$""", RegexOption.MULTILINE)
    /** What GOAT writes around the words of an agent for the engine. */
    private val FOR_THE_ENGINE = Regex("""\[GOAT:[^\]\n]*]|<goat_skill\b[\s\S]*?</goat_skill>|</?goat_skill\b[^>]*>""", RegexOption.IGNORE_CASE)
    /** One question with one colon can be cut in one place only. */
    private val ONE_ANSWER = Regex("""- (?:(?!: ).)+: ((?:(?!: ).)+)""")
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
        CLOSED.find(note)?.let { return if (askOf(it.groupValues[1])?.closing != null) null else GoatBotDecisionNote.Closed }

        val full = ANSWERED.find(note) ?: return GoatBotDecisionNote.Answered(joined(unknown(note)))
        val (itemId, answer, by) = full.destructured
        val byAgent = by.trim() != THE_PERSON
        val ask = askOf(itemId)
        val told = ask?.let { told(answer, it.asRequest().questions, byAgent) } ?: told(answer, byAgent)
        if (ask != null && told.reason == null && ask.shows(told)) return null
        return GoatBotDecisionNote.Answered(line(told, ask, byAgent))
    }

    /**
     * A note in a form that this app does not know. Only the lines that are the computer's for certain are left out: the title, the ids and who
     * answered. A new line stays, because it can be the answer.
     */
    private fun unknown(note: String): List<String> {
        val id = ID_LINE.find(note)
        val answerAt = note.indexOf("\nAnswer:")
        val body = when {
            id != null -> note.substring(id.range.last + 1)
            answerAt >= 0 -> note.substring(answerAt)
            else -> note.substringAfter('\n', "")
        }
        val lines = body.trim('\n').split("\n").toMutableList()
        val byAt = lines.indexOfLast(BY_LINE::matches)
        val by = if (byAt >= 0) lines.removeAt(byAt).substringAfter(": ") else THE_PERSON
        lines[0] = lines.firstOrNull().orEmpty().removePrefix("Answer:")
        val ids = listOfNotNull(id?.groupValues?.get(1), by.takeIf { it != THE_PERSON })
            .flatMap { listOf(it) + it.split(":").drop(1) }.filter(String::isNotBlank).sortedByDescending(String::length)
        return lines.mapNotNull { line ->
            val without = ids.fold(line) { words, one -> words.replace(one, "") }
            without.takeUnless { it != line && it.substringAfter(':').isBlank() }
        }
    }

    /** One answer in words, or a line for each question. Only an agent adds a reason. */
    private fun told(answer: String, byAgent: Boolean): Told {
        val reasonAt = if (byAgent) answer.lastIndexOf(NOTE) else -1
        val words = if (reasonAt >= 0) answer.substring(0, reasonAt) else answer
        val lines = words.trim('\n').split("\n")
        // Without the questions nobody knows which line begins one, so the lines stay as they are.
        val shown = if (!words.startsWith("\n")) lines else lines.singleOrNull()?.let(ONE_ANSWER::matchEntire)?.let { listOf(it.groupValues[1]) }
            ?: lines.filterNot { it.startsWith("- ") && it.endsWith(": " + NO_ANSWER) }.map { it.removePrefix("- ") }
        return Told(shown, if (reasonAt >= 0) answer.substring(reasonAt + NOTE.length) else null)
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
        val there = copy(selectedAnswer = told.answers.filter { it != NO_ANSWER }.joinToString(", "), closing = null).shownAnswer()?.text ?: return false
        return here.replace(SPACES, " ").trim() == there.replace(SPACES, " ").trim()
    }

    /** The log has the value of an option. The person knows its label. */
    private fun InlineAskPayload.label(answer: String, index: Int): String {
        val question = questions.getOrNull(index)
        val one = if (question == null) this else copy(questions = listOf(question), options = question.options.map { it.label })
        return one.copy(selectedAnswer = answer, closing = null).shownAnswer()?.text ?: answer
    }

    private fun line(told: Told, ask: InlineAskPayload?, byAgent: Boolean): String {
        val answers = told.answers.mapIndexed { index, answer -> if (ask == null || answer == NO_ANSWER) answer else ask.label(answer, index) }
        val words = answers.filter { it != NO_ANSWER } + listOfNotNull(told.reason)
        // What an agent passes on can hold a note of its own. Words of the person stay as they are.
        return joined(if (byAgent) words.joinToString("\n").withoutInnerNote().split("\n") else words)
    }

    private fun String.withoutInnerNote(): String = replace(FOR_THE_ENGINE, "").let { if (INNER_ID.containsMatchIn(it)) it.replace(INNER_LINES, "") else it }

    private fun joined(words: List<String>): String =
        words.flatMap { it.split("\n") }.map { it.replace(SPACES, " ").trim() }.filter(String::isNotEmpty).joinToString(" · ")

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
