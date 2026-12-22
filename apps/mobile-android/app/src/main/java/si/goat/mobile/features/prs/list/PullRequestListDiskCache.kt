package si.goat.mobile.features.prs.list

import android.content.Context
import java.io.File
import java.io.FileOutputStream
import java.security.MessageDigest
import java.util.UUID
import java.util.WeakHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestChecksState
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestLabel
import si.goat.mobile.features.prs.data.PullRequestListEntry
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestMergeability
import si.goat.mobile.features.prs.data.PullRequestProviderSummary
import si.goat.mobile.features.prs.data.PullRequestReviewDecision
import si.goat.mobile.features.prs.data.PullRequestStackMembership
import si.goat.mobile.features.prs.data.PullRequestState

/**
 * The first page of each pull request list, saved on this device so it stays readable while its machine is offline
 * (RN `cachedPullRequestList`, state/pull-requests.ts:26-36, read by usePullRequestList.ts:41).
 *
 * One JSON file per machine and list input. Paging cursors and errors are not saved: a saved page is read-only history,
 * and the next answer from the host replaces it. Unreadable, foreign or old files read as "nothing saved".
 */
class PullRequestListDiskCache(
    private val directory: File,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val clockMs: () -> Long = System::currentTimeMillis,
) {
    private val lock = Any()

    suspend fun load(environmentId: String, input: PullRequestListInput): PullRequestListResult? = withContext(ioDispatcher) {
        synchronized(lock) {
            val file = fileFor(environmentId, input)
            if (!file.isFile) return@synchronized null
            // Reading counts as use, so searches push out other searches before the list an offline machine shows.
            runCatching { decode(file.readText(Charsets.UTF_8), environmentId, inputKey(input)) }.getOrNull()
                ?.also { file.setLastModified(clockMs()) }
        }
    }

    /**
     * Saves [result] unless the host did not really answer (no rows, no signed-in viewer). Returns whether it was written.
     * [pairedWith] is the paired machine that carried the answer; the file is deleted with that pairing.
     */
    suspend fun save(
        environmentId: String,
        input: PullRequestListInput,
        result: PullRequestListResult,
        pairedWith: String = environmentId,
    ): Boolean {
        val answered = result.entries.isNotEmpty() || (result.viewers.isNotEmpty() && result.errors.isEmpty())
        if (!answered || input.cursors != null) return false
        return withContext(ioDispatcher) {
            val payload = encode(environmentId, inputKey(input), result, pairedWith).toByteArray(Charsets.UTF_8)
            if (payload.size > MAX_FILE_BYTES) return@withContext false
            synchronized(lock) { write(fileFor(environmentId, input), payload).also { prune() } }
        }
    }

    /** Drops every list saved for a machine that no longer lets this phone read it. */
    suspend fun forget(environmentId: String) {
        withContext(ioDispatcher) {
            synchronized(lock) {
                val prefix = digest(environmentId, ENVIRONMENT_DIGEST_CHARS) + "-"
                directory.listFiles().orEmpty().filter { it.name.startsWith(prefix) }.forEach { it.delete() }
            }
        }
    }

    /** Deletes the lists of every machine that no longer belongs to one of [paired]. */
    suspend fun keepPairings(paired: Set<String>) {
        withContext(ioDispatcher) {
            synchronized(lock) {
                directory.listFiles().orEmpty().filter { it.extension == "json" }.forEach { file ->
                    val owner = runCatching { JSONObject(file.readText(Charsets.UTF_8)).optString("pairedWith") }.getOrNull()
                    if (owner !in paired) file.delete()
                }
            }
        }
    }

    private fun write(file: File, payload: ByteArray): Boolean {
        if (!directory.isDirectory && !directory.mkdirs()) return false
        val temp = File(directory, ".${UUID.randomUUID()}.tmp")
        return try {
            FileOutputStream(temp).use { out ->
                out.write(payload)
                out.fd.sync()
            }
            temp.renameTo(file)
        } catch (_: java.io.IOException) {
            false
        } finally {
            temp.delete()
        }
    }

    private fun prune() {
        val oldest = clockMs() - MAX_AGE_MS
        directory.listFiles().orEmpty()
            .sortedByDescending { it.lastModified() }
            .forEachIndexed { index, file -> if (index >= MAX_FILES || file.lastModified() < oldest) file.delete() }
    }

    private fun fileFor(environmentId: String, input: PullRequestListInput): File =
        File(directory, digest(environmentId, ENVIRONMENT_DIGEST_CHARS) + "-" + digest(inputKey(input), INPUT_DIGEST_CHARS) + ".json")

    private fun digest(value: String, chars: Int): String =
        MessageDigest.getInstance("SHA-256").digest(value.toByteArray(Charsets.UTF_8))
            .joinToString("") { (it.toInt() and 0xFF).toString(16).padStart(2, '0') }.take(chars)

    private fun encode(environmentId: String, key: String, result: PullRequestListResult, pairedWith: String): String = JSONObject()
        .put("version", SCHEMA_VERSION)
        .put("environmentId", environmentId)
        .put("pairedWith", pairedWith)
        .put("input", key)
        .put("savedAtMs", clockMs())
        .put("viewers", JSONObject().apply { result.viewers.forEach { (host, viewer) -> put(host, viewer) } })
        .put("providers", JSONArray().apply { result.providers.forEach { put(encodeProvider(it)) } })
        .put("entries", JSONArray().apply { result.entries.forEach { put(encodeEntry(it)) } })
        .toString()

    private fun decode(raw: String, environmentId: String, key: String): PullRequestListResult? {
        val root = JSONObject(raw)
        if (root.optInt("version") != SCHEMA_VERSION || root.optString("environmentId") != environmentId || root.optString("input") != key) return null
        if (root.getLong("savedAtMs") < clockMs() - MAX_AGE_MS) return null
        val viewers = root.getJSONObject("viewers")
        return PullRequestListResult(
            viewers = viewers.keys().asSequence().associateWith(viewers::getString),
            providers = root.getJSONArray("providers").objects().map(::decodeProvider),
            entries = root.getJSONArray("entries").objects().map(::decodeEntry),
            errors = emptyList(),
            truncated = false,
            nextCursors = emptyMap(),
        )
    }

    private fun encodeProvider(p: PullRequestProviderSummary): JSONObject = JSONObject()
        .put("host", p.host).put("kind", p.kind).put("searchesOnHost", p.searchesOnHost)
        .put("projectCount", p.projectCount).put("configured", p.configured)
        .putOpt("detail", p.detail).putOpt("projectIds", p.projectIds?.let(::JSONArray))

    private fun decodeProvider(o: JSONObject) = PullRequestProviderSummary(
        host = o.getString("host"), kind = o.getString("kind"), searchesOnHost = o.getBoolean("searchesOnHost"),
        projectCount = o.getInt("projectCount"), configured = o.getBoolean("configured"),
        detail = o.stringOrNull("detail"), projectIds = o.optJSONArray("projectIds")?.strings(),
    )

    private fun encodeEntry(e: PullRequestListEntry): JSONObject = JSONObject()
        .put("provider", e.provider).put("host", e.host).put("projectId", e.projectId).put("projectTitle", e.projectTitle)
        .put("repository", e.repository).put("number", e.number).put("title", e.title).put("url", e.url)
        .putOpt("author", e.author?.let { a ->
            JSONObject().put("login", a.login).putOpt("name", a.name).putOpt("avatarUrl", a.avatarUrl).put("isBot", a.isBot)
        })
        .put("headBranch", e.headBranch).put("baseBranch", e.baseBranch).put("state", e.state.wire).put("isDraft", e.isDraft)
        .put("mergeability", e.mergeability.wire).put("additions", e.additions).put("deletions", e.deletions)
        .put("createdAt", e.createdAt).put("updatedAt", e.updatedAt).put("viewerReviewRequested", e.viewerReviewRequested)
        .put("labels", JSONArray().apply {
            e.labels.forEach { put(JSONObject().put("name", it.name).putOpt("color", it.color).putOpt("description", it.description)) }
        })
        .putOpt("reviewDecision", e.reviewDecision?.wire).putOpt("checksState", e.checksState?.wire)
        .put("rebaseRequired", e.rebaseRequired)
        .putOpt("stack", e.stack?.let { s ->
            JSONObject().put("number", s.number).put("position", s.position).put("size", s.size).put("base", s.base)
        })

    private fun decodeEntry(o: JSONObject) = PullRequestListEntry(
        provider = o.getString("provider"), host = o.getString("host"),
        projectId = o.getString("projectId"), projectTitle = o.getString("projectTitle"),
        repository = o.getString("repository"), number = o.getInt("number"), title = o.getString("title"), url = o.getString("url"),
        author = o.optJSONObject("author")?.let { a ->
            PullRequestActor(a.getString("login"), a.stringOrNull("name"), a.stringOrNull("avatarUrl"), a.optBoolean("isBot"))
        },
        headBranch = o.getString("headBranch"), baseBranch = o.getString("baseBranch"),
        state = PullRequestState.entries.first { it.wire == o.getString("state") },
        isDraft = o.getBoolean("isDraft"),
        mergeability = PullRequestMergeability.entries.first { it.wire == o.getString("mergeability") },
        additions = o.getInt("additions"), deletions = o.getInt("deletions"),
        createdAt = o.getString("createdAt"), updatedAt = o.getString("updatedAt"),
        viewerReviewRequested = o.getBoolean("viewerReviewRequested"),
        labels = o.getJSONArray("labels").objects().map {
            PullRequestLabel(it.getString("name"), it.stringOrNull("color"), it.stringOrNull("description"))
        },
        reviewDecision = o.stringOrNull("reviewDecision")?.let { wire -> PullRequestReviewDecision.entries.firstOrNull { it.wire == wire } },
        checksState = o.stringOrNull("checksState")?.let { wire -> PullRequestChecksState.entries.firstOrNull { it.wire == wire } },
        rebaseRequired = o.optBoolean("rebaseRequired"),
        stack = o.optJSONObject("stack")?.let {
            PullRequestStackMembership(it.getInt("number"), it.getInt("position"), it.getInt("size"), it.getString("base"))
        },
    )

    private fun JSONObject.stringOrNull(key: String): String? = if (isNull(key)) null else getString(key)
    private fun JSONArray.objects(): List<JSONObject> = List(length()) { getJSONObject(it) }
    private fun JSONArray.strings(): List<String> = List(length()) { getString(it) }

    companion object {
        private const val DIRECTORY = "pull-request-lists"
        private const val SCHEMA_VERSION = 1
        private const val ENVIRONMENT_DIGEST_CHARS = 16
        private const val INPUT_DIGEST_CHARS = 40
        private const val MAX_FILE_BYTES = 1024 * 1024
        internal const val MAX_FILES = 48
        internal const val MAX_AGE_MS = 30L * 24 * 60 * 60 * 1000

        private val byClient = WeakHashMap<GoatCoreClient, PullRequestListDiskCache>()
        private val _latest = MutableStateFlow<PullRequestListDiskCache?>(null)

        /** The cache of the app's current client, for the connection that knows when a pairing ends. */
        internal val latest: StateFlow<PullRequestListDiskCache?> = _latest.asStateFlow()

        /** Pull request titles are account data, so the files stay out of device backups. */
        fun forContext(context: Context): PullRequestListDiskCache =
            PullRequestListDiskCache(File(context.applicationContext.noBackupFilesDir, DIRECTORY))

        /** Gives the list of [client] a disk cache; the route registration calls this before the list is drawn. */
        internal fun attach(client: GoatCoreClient, context: Context) = synchronized(byClient) {
            _latest.value = byClient.getOrPut(client) { forContext(context) }
        }

        internal fun attachedTo(client: GoatCoreClient): PullRequestListDiskCache? = synchronized(byClient) { byClient[client] }

        /** The host's refusal of a frame this pairing may not send (phone_denial.rs): saved rows must not outlive it. */
        internal fun isReadRefusal(message: String): Boolean =
            "not_authorized" in message || "is not allowed on a phone connection" in message

        /** A stable name for one list input, without its paging cursors. */
        internal fun inputKey(input: PullRequestListInput): String = JSONArray()
            .put(input.state.wire).put(input.involvement?.wire).put(input.projectId).put(input.projectIds?.let(::JSONArray))
            .put(input.host).put(input.includeUpstream).put(input.limit).put(input.query)
            .put(input.filters?.takeUnless { it.isEmpty }?.let { f ->
                JSONArray().put(f.draft?.wire).put(f.review?.wire).put(f.checks?.wire).put(f.author)
                    .put(f.labels?.let { groups -> JSONArray(groups.map(::JSONArray)) }).put(f.excludedLabels?.let(::JSONArray))
            })
            .toString()
    }
}

/** Reads list pages from their machines and keeps the first page of each on this device. */
internal class PullRequestListSource(
    private val coreClient: GoatCoreClient,
    private val diskCache: PullRequestListDiskCache?,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher,
) {
    val savesPages: Boolean get() = diskCache != null

    /** Asks [environment] for one page. Saving it, or dropping what a refused machine had saved, does not delay the answer. */
    suspend fun list(environment: PullRequestEnvironment, input: PullRequestListInput, fallbackMessage: String): CoreValueResult<PullRequestListResult> {
        val response = try {
            coreClient.listPullRequests(environment.id, input)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            CoreValueResult.Failure(error.message?.takeIf { it.isNotBlank() } ?: fallbackMessage)
        }
        val cache = diskCache ?: return response
        if (response is CoreValueResult.Success) {
            scope.launch(dispatcher) { cache.save(environment.id, input, response.value, environment.pairedEnvironmentId) }
        } else if (isReadRefusal(response)) {
            scope.launch(dispatcher) { cache.forget(environment.id) }
        }
        return response
    }

    suspend fun saved(environment: PullRequestEnvironment, input: PullRequestListInput): PullRequestListResult? =
        diskCache?.load(environment.id, input)

    fun isReadRefusal(response: CoreValueResult<PullRequestListResult>): Boolean =
        response is CoreValueResult.Failure && PullRequestListDiskCache.isReadRefusal(response.message)
}
