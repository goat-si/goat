package si.goat.mobile.features.bots

import si.goat.mobile.core.ffi.DirectReplyArtifactsUniFfi
import si.goat.mobile.core.ffi.RustReplyArtifactEntry
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.threads.ThreadFeedItem

/**
 * The artifacts a chat shows as cards: what a run made or changed, and what a reply links. The rules are the shared core's (reply_cards.rs).
 * A card is a row of its own under the reply, so it stays in sight when the reply is folded.
 */
internal class BotReplyArtifacts {
    private class Anchor(val runId: String?, val atMillis: Long, /** Null for a reply, which stands in the chat itself. */ val place: Int?)

    private val entries = ArrayList<RustReplyArtifactEntry>()
    private val anchors = LinkedHashMap<String, Anchor>()

    fun reply(item: ThreadFeedItem, shown: String, atMillis: Long) {
        if (item.isStreaming) return
        entries += RustReplyArtifactEntry.Reply(item.id, item.runId, shown)
        anchors[item.id] = Anchor(item.runId, atMillis, place = null)
    }

    /** Notes a finished tool call that names an artifact, where [place] rows stand before it. */
    fun call(item: ThreadFeedItem, atMillis: Long, place: Int) {
        val call = item.artifactCall ?: return
        val id = "call:" + item.id
        entries += RustReplyArtifactEntry.Call(id, item.runId, call.toolName, call.inputJson, call.outputJson)
        anchors[id] = Anchor(item.runId, atMillis, place)
    }

    fun placeIn(rows: MutableList<GoatBotEntry>) {
        if (entries.none { it is RustReplyArtifactEntry.Call || (it as RustReplyArtifactEntry.Reply).markdown.contains("goat-artifact://") }) return
        val cards = DirectReplyArtifactsUniFfi.place(entries).groupBy { it.anchorId }
        if (cards.isEmpty()) return
        val seen = HashSet<String>()
        val out = ArrayList<GoatBotEntry>(rows.size + cards.size)
        fun add(anchorId: String, anchor: Anchor) = cards[anchorId].orEmpty().forEach { card ->
            // A run shows an artifact once, so the row keeps its name when it moves from the call to the reply.
            val id = "artifact-" + card.artifactId + "-" + (anchor.runId ?: anchorId)
            if (seen.add(id)) out += GoatBotEntry.Artifact(id, anchor.atMillis, card.artifactId, card.title, card.version, card.kind, card.host)
        }
        val calls = ArrayDeque(anchors.entries.filter { it.value.place != null })
        for (index in 0..rows.size) {
            while (calls.isNotEmpty() && calls.first().value.place!! <= index) calls.removeFirst().let { add(it.key, it.value) }
            val row = rows.getOrNull(index) ?: continue
            out += row
            if (row is GoatBotEntry.Bot) anchors[row.id]?.let { add(row.id, it) }
        }
        rows.clear()
        rows += out
    }
}
