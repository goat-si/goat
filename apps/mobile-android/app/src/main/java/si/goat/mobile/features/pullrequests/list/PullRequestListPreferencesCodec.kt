package si.goat.mobile.features.pullrequests.list

import si.goat.mobile.features.pullrequests.data.PullRequestChecksFilter
import si.goat.mobile.features.pullrequests.data.PullRequestDraftFilter
import si.goat.mobile.features.pullrequests.data.PullRequestInvolvement
import si.goat.mobile.features.pullrequests.data.PullRequestListFilters
import si.goat.mobile.features.pullrequests.data.PullRequestListState
import si.goat.mobile.features.pullrequests.data.PullRequestReviewFilter

/** Decoded representation returned by [PullRequestListPreferencesCodec.decode]. */
internal data class DecodedPullRequestListPreferences(
    val preferences: PullRequestListPreferences = PullRequestListPreferences(),
    val savedViews: List<PullRequestSavedView> = emptyList(),
    val overflowTail: List<PullRequestSavedView> = emptyList(),
    val savedViewsStatus: SavedViewsStatus? = null,
)

/**
 * Pure-Kotlin versioned (`v1`) serializer for PR list controls and saved views.
 *
 * Uses a self-delimited tagged format (no `org.json` or external library dependency) so it runs
 * identically in plain JVM unit tests and on Android devices. Every string is length-prefixed
 * (`<len>:<utf16-chars>`), making escaping of quotes, newlines, delimiters, and Unicode exact.
 *
 * Format:
 * `PRPREFS|v1|<selectedEnvOpt>|<controlsCount>|<envKey><controls>...|<viewsCount>|<view>...`
 */
internal object PullRequestListPreferencesCodec {
    private const val HEADER = "PRPREFS"
    private const val VERSION = "v1"

    fun encode(
        preferences: PullRequestListPreferences,
        savedViews: List<PullRequestSavedView>,
    ): String {
        val out = Writer()
        out.str(HEADER)
        out.str(VERSION)
        out.optStr(preferences.environmentId)
        out.int(preferences.controls.size)
        for ((envKey, controls) in preferences.controls) {
            out.str(envKey)
            writeControls(out, controls)
        }
        out.int(savedViews.size)
        for (view in savedViews) {
            out.str(view.id)
            out.str(view.name)
            out.optStr(view.environmentId)
            writeControls(out, view.controls)
            out.str(view.query)
        }
        return out.build()
    }

    fun decode(raw: String): DecodedPullRequestListPreferences {
        if (raw.isBlank()) return DecodedPullRequestListPreferences()
        val reader = Reader(raw)
        return try {
            val header = reader.str()
            val version = reader.str()
            if (header != HEADER || version != VERSION) {
                return DecodedPullRequestListPreferences(savedViewsStatus = SavedViewsStatus.UNREADABLE)
            }
            val envId = reader.optStr()
            val controlsCount = reader.int()
            if (controlsCount < 0 || controlsCount > 500) {
                return DecodedPullRequestListPreferences(savedViewsStatus = SavedViewsStatus.UNREADABLE)
            }
            val controlsMap = LinkedHashMap<String, PullRequestListControls>(controlsCount)
            repeat(controlsCount) {
                val key = reader.str()
                val controls = readControls(reader)
                if (controls != null) controlsMap[key] = controls
            }
            val preferences = PullRequestListPreferences(environmentId = envId, controls = controlsMap)
            val viewsCount = reader.int()
            if (viewsCount < 0 || viewsCount > 5_000) {
                return DecodedPullRequestListPreferences(
                    preferences = preferences,
                    savedViewsStatus = SavedViewsStatus.UNREADABLE,
                )
            }
            val allViews = ArrayList<PullRequestSavedView>(viewsCount)
            repeat(viewsCount) {
                val id = reader.str()
                val name = reader.str()
                val viewEnv = reader.optStr()
                val controls = readControls(reader)
                val query = reader.str()
                if (controls != null) {
                    val candidate = PullRequestSavedView(id, name, viewEnv, controls, query)
                    if (isValidSavedView(candidate)) allViews.add(candidate)
                }
            }
            if (!reader.atEnd()) {
                return DecodedPullRequestListPreferences(
                    preferences = preferences,
                    savedViewsStatus = SavedViewsStatus.UNREADABLE,
                )
            }
            val status = if (viewsCount > PULL_REQUEST_SAVED_VIEWS_MAX_COUNT) {
                SavedViewsStatus.OVERFLOW
            } else {
                null
            }
            DecodedPullRequestListPreferences(
                preferences = preferences,
                savedViews = allViews.take(PULL_REQUEST_SAVED_VIEWS_MAX_COUNT),
                overflowTail = allViews.drop(PULL_REQUEST_SAVED_VIEWS_MAX_COUNT),
                savedViewsStatus = status,
            )
        } catch (_: Throwable) {
            DecodedPullRequestListPreferences(savedViewsStatus = SavedViewsStatus.UNREADABLE)
        }
    }

    private fun writeControls(out: Writer, controls: PullRequestListControls) {
        out.str(controls.state.wire)
        out.str(controls.involvement.wire)
        out.str(controls.sort.wire)
        out.optStr(controls.projectId)
        out.optStr(controls.projectEnvironmentId)
        out.bool(controls.includeUpstream)
        out.optStr(controls.filters.draft?.wire)
        out.optStr(controls.filters.review?.wire)
        out.optStr(controls.filters.checks?.wire)
        out.optStr(controls.filters.author)
        val labels = controls.filters.labels.orEmpty()
        out.int(labels.size)
        for (group in labels) {
            out.int(group.size)
            for (name in group) out.str(name)
        }
        val excluded = controls.filters.excludedLabels.orEmpty()
        out.int(excluded.size)
        for (name in excluded) out.str(name)
    }

    private fun readControls(reader: Reader): PullRequestListControls? {
        val stateWire = reader.str()
        val involvementWire = reader.str()
        val sortWire = reader.str()
        val projectId = reader.optStr()
        val projectEnvId = reader.optStr()
        val includeUpstream = reader.bool()
        val draftWire = reader.optStr()
        val reviewWire = reader.optStr()
        val checksWire = reader.optStr()
        val author = reader.optStr()
        val labelGroupCount = reader.int()
        if (labelGroupCount < 0 || labelGroupCount > 100) return null
        val labels = ArrayList<List<String>>(labelGroupCount)
        repeat(labelGroupCount) {
            val size = reader.int()
            if (size < 0 || size > 100) return null
            val group = ArrayList<String>(size)
            repeat(size) { group.add(reader.str()) }
            if (group.isNotEmpty()) labels.add(group)
        }
        val excludedCount = reader.int()
        if (excludedCount < 0 || excludedCount > 100) return null
        val excluded = ArrayList<String>(excludedCount)
        repeat(excludedCount) { excluded.add(reader.str()) }

        val state = PullRequestListState.entries.firstOrNull { it.wire == stateWire } ?: return null
        val involvement = PullRequestInvolvement.entries.firstOrNull { it.wire == involvementWire } ?: return null
        val sort = PullRequestListSort.fromWire(sortWire) ?: return null
        val draft = draftWire?.let { w -> PullRequestDraftFilter.entries.firstOrNull { it.wire == w } ?: return null }
        val review = reviewWire?.let { w -> PullRequestReviewFilter.entries.firstOrNull { it.wire == w } ?: return null }
        val checks = checksWire?.let { w -> PullRequestChecksFilter.entries.firstOrNull { it.wire == w } ?: return null }

        return PullRequestListControls(
            state = state,
            involvement = involvement,
            filters = PullRequestListFilters(
                draft = draft,
                review = review,
                checks = checks,
                labels = labels.takeIf { it.isNotEmpty() },
                excludedLabels = excluded.takeIf { it.isNotEmpty() },
                author = author,
            ),
            projectId = projectId,
            projectEnvironmentId = projectEnvId,
            includeUpstream = includeUpstream,
            sort = sort,
        )
    }

    private class Writer {
        private val sb = StringBuilder()

        fun int(value: Int) {
            sb.append(value).append('|')
        }

        fun bool(value: Boolean) {
            sb.append(if (value) '1' else '0').append('|')
        }

        fun str(value: String) {
            sb.append(value.length).append(':').append(value).append('|')
        }

        fun optStr(value: String?) {
            if (value == null) {
                sb.append("-1|")
            } else {
                str(value)
            }
        }

        fun build(): String = sb.toString()
    }

    private class Reader(private val input: String) {
        private var pos = 0

        fun atEnd(): Boolean = pos == input.length

        fun int(): Int {
            val sep = input.indexOf('|', pos)
            if (sep < 0) error("Missing delimiter")
            val parsed = input.substring(pos, sep).toInt()
            pos = sep + 1
            return parsed
        }

        fun bool(): Boolean = when (int()) {
            0 -> false
            1 -> true
            else -> error("Invalid boolean")
        }

        fun str(): String {
            val colon = input.indexOf(':', pos)
            if (colon < 0) error("Missing string length")
            val len = input.substring(pos, colon).toInt()
            if (len < 0) error("Negative string length")
            val start = colon + 1
            val end = start + len
            if (end >= input.length || input[end] != '|') error("Truncated string")
            pos = end + 1
            return input.substring(start, end)
        }

        fun optStr(): String? {
            if (input.startsWith("-1|", pos)) {
                pos += 3
                return null
            }
            return str()
        }
    }
}
