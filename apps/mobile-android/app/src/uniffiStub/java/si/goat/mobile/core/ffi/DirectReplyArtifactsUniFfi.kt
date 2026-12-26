package si.goat.mobile.core.ffi

import org.json.JSONObject
import si.goat.mobile.features.richcontent.markdown.parseArtifactLinkHref

/**
 * Stands in for reply_artifacts_ffi.rs on a JVM without the Rust library. An app never contains it. ReplyArtifactsGoldenTest holds it to
 * the golden vectors of the core.
 */
internal object DirectReplyArtifactsUniFfi : ReplyArtifactsFfi {
    private class Placed(val at: Int, val run: String?, var card: RustReplyArtifactCard)

    private val CODE = Regex("(?s)\u0060{3}.*?\u0060{3}|\u0060[^\u0060]*\u0060")
    private val LINK = Regex("""(?<!!)\[([^\]]*)]\((goat-artifact://[^)\s]*)\)""")
    private val WRITE = Regex("""(?:^|[._:-])goat_artifact_(?:create|update|promote)$""")
    private val WRITE_PATHS = setOf("artifact.create", "artifact.update", "artifact.promote")

    override fun place(entries: List<RustReplyArtifactEntry>): List<RustReplyArtifactCard> {
        val lastReply = HashMap<String, Int>()
        entries.forEachIndexed { at, entry -> if (entry is RustReplyArtifactEntry.Reply) entry.runId?.let { lastReply[it] = at } }
        val linked = ArrayList<Placed>()
        val saved = ArrayList<Placed>()
        entries.forEachIndexed { at, entry ->
            when (entry) {
                is RustReplyArtifactEntry.Reply -> links(entry).forEach { card ->
                    if (entry.runId != null) linked.removeAll { it.run == entry.runId && it.card.artifactId == card.artifactId }
                    linked += Placed(at, entry.runId, card)
                }
                is RustReplyArtifactEntry.Call -> {
                    val reply = entry.runId?.let(lastReply::get)?.takeIf { it > at }
                    var card = written(entry, anchor = reply?.let { (entries[it] as RustReplyArtifactEntry.Reply).id } ?: entry.id) ?: return@forEachIndexed
                    val old = saved.firstOrNull { entry.runId != null && it.run == entry.runId && it.card.artifactId == card.artifactId }
                    if (old != null) {
                        saved.remove(old)
                        val newer = if ((old.card.version ?: 0) > (card.version ?: 0)) old.card else card
                        val older = if (newer === card) old.card else card
                        card = card.copy(version = newer.version, title = newer.title ?: older.title, kind = card.kind ?: old.card.kind)
                    }
                    saved += Placed(reply ?: at, entry.runId, card)
                }
            }
        }
        for (link in linked) {
            val call = saved.firstOrNull { link.run != null && it.run == link.run && it.card.artifactId == link.card.artifactId } ?: continue
            saved.remove(call)
            link.card = link.card.copy(
                title = call.card.title ?: link.card.title, kind = call.card.kind, version = link.card.version ?: call.card.version, host = null,
            )
        }
        return (linked + saved).sortedBy { it.at }.map { it.card }
    }

    private fun links(reply: RustReplyArtifactEntry.Reply): List<RustReplyArtifactCard> = LINK.findAll(reply.markdown.replace(CODE, "")).mapNotNull { match ->
        parseArtifactLinkHref(match.groupValues[2])?.let { RustReplyArtifactCard(reply.id, it.artifactId, match.groupValues[1], null, it.version, it.host) }
    }.distinctBy { it.artifactId }.take(8).toList()

    private fun written(call: RustReplyArtifactEntry.Call, anchor: String): RustReplyArtifactCard? {
        val path = runCatching { JSONObject(call.inputJson).optString("path") }.getOrNull()
        if (!(call.toolName.endsWith("goat_call") && path in WRITE_PATHS) && !WRITE.containsMatchIn(call.toolName)) return null
        val artifact = runCatching { JSONObject(call.outputJson).getJSONObject("artifact") }.getOrNull() ?: return null
        fun text(key: String) = artifact.optString(key).takeIf(String::isNotBlank)
        return RustReplyArtifactCard(
            anchor, text("artifactId") ?: return null, text("title"), text("kind"), artifact.optInt("version").takeIf { it > 0 }, null,
        )
    }
}
