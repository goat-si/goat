package si.goat.mobile.features.threads.find

import org.json.JSONObject
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.ThreadMessageSearchMatch

/**
 * The matches of a thread search, with the names of the machines that did not answer it. It is a plain list for
 * callers that only read matches.
 */
internal class ThreadSearchMatches(
    private val matches: List<ThreadMessageSearchMatch>,
    val unavailableHosts: List<String>,
) : AbstractList<ThreadMessageSearchMatch>() {
    override val size: Int get() = matches.size

    override fun get(index: Int): ThreadMessageSearchMatch = matches[index]
}

/** The machines that did not answer the search that gave these matches. */
internal val List<ThreadMessageSearchMatch>.unavailableSearchHosts: List<String>
    get() = (this as? ThreadSearchMatches)?.unavailableHosts.orEmpty()

/** One connection asked in a thread search: the machine itself ([includesLocal]) and the ones it relays. */
internal class ThreadSearchTarget(val transportEnvironmentId: String, val includesLocal: Boolean, val relayedHostIds: Set<String>) {
    fun hostIds(): List<String> = listOfNotNull(transportEnvironmentId.takeIf { includesLocal }) + relayedHostIds
}

/** What one connection answered; [reply] is null when it failed. */
internal class ThreadSearchAnswer(val target: ThreadSearchTarget, val reply: ThreadSearchReply?)

/** `command_result.value.searchThreads` (`crates/goat2-contracts/src/thread_search.rs:381-425`). */
internal class ThreadSearchReply(val matches: List<ThreadMessageSearchMatch>, val unavailableHosts: List<UnavailableHost>) {
    class UnavailableHost(val id: String, val name: String)

    companion object {
        /** Null when the answer is not a search result. */
        fun parse(rawJson: String, transportEnvironmentId: String): ThreadSearchReply? {
            val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
            val results = root.optJSONObject("searchThreads") ?: root
            val matches = results.optJSONArray("matches") ?: results.optJSONArray("hits")
                ?: root.optJSONArray("matches") ?: root.optJSONArray("hits") ?: return null
            val unavailable = results.optJSONArray("unavailableHosts")
            return ThreadSearchReply(
                matches = (0 until matches.length()).mapNotNull { index ->
                    matches.optJSONObject(index)?.let { parseMatch(it, index, transportEnvironmentId) }
                },
                unavailableHosts = (0 until (unavailable?.length() ?: 0)).mapNotNull { index ->
                    val host = unavailable?.optJSONObject(index) ?: return@mapNotNull null
                    val id = host.text("host").trim()
                    UnavailableHost(id, host.text("name").trim().ifEmpty { id }).takeIf { it.name.isNotEmpty() }
                },
            )
        }

        private fun parseMatch(hit: JSONObject, index: Int, transportEnvironmentId: String) = ThreadMessageSearchMatch(
            environmentId = hit.text("host").trim().ifEmpty { transportEnvironmentId },
            threadId = hit.text("threadId"),
            messageId = hit.text("messageId").ifBlank { "hit-$index" },
            source = hit.text("source").ifBlank { "assistant" },
            snippet = hit.text("snippet"),
            quality = if (hit.isNull("quality")) null else hit.optDouble("quality"),
            hits = if (hit.isNull("hits")) null else hit.optInt("hits"),
            messageCreatedAt = hit.text("messageCreatedAt").ifBlank { null },
            runId = hit.text("runId").trim().ifEmpty { null },
        )

        private fun JSONObject.text(key: String): String = if (isNull(key)) "" else optString(key, "")
    }
}

/**
 * The names of the machines a search is missing: every machine behind a connection that failed, and the ones a
 * connection said it could not reach. A search of one machine does not name others.
 */
internal fun unavailableSearchHostNames(
    answers: List<ThreadSearchAnswer>,
    requestedIds: Set<String>,
    hosts: List<HostConnectionSummary>,
): List<String> {
    val hostById = hosts.associateBy { it.id }
    val answeredNames = answers.filter { it.reply != null && it.target.includesLocal }
        .mapNotNullTo(HashSet()) { hostById[it.target.transportEnvironmentId]?.name }
    val failed = answers.filter { it.reply == null }.flatMap { it.target.hostIds() }.map { hostById[it]?.name ?: it }
    val reported = answers.flatMap { it.reply?.unavailableHosts.orEmpty() }.filter { host ->
        requestedIds.size != 1 || host.id in requestedIds || hostById[requestedIds.first()]?.name == host.name
    }.map { hostById[it.id]?.name ?: it.name }
    return (failed + reported).distinct().filterNot(answeredNames::contains)
}
