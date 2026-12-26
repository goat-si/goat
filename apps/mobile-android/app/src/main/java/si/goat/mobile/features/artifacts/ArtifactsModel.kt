package si.goat.mobile.features.artifacts

import androidx.annotation.StringRes
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.BarChart
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.Language
import androidx.compose.ui.graphics.vector.ImageVector
import java.text.DateFormat
import java.util.Date
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactVersionRecord

/** The host's cap on pinned versions per artifact (goat2-contracts ARTIFACT_MAX_PINNED_VERSIONS). */
const val ARTIFACT_MAX_PINNED_VERSIONS: Int = 25

/** The host's largest list page (goat2-host-store LIST_MAX_LIMIT). */
const val ARTIFACT_LIST_PAGE: Int = 100

/** Most artifacts one host keeps (goat2-contracts ARTIFACT_MAX_ARTIFACTS), so the most pages read. */
const val ARTIFACT_LIST_MAX_PAGES: Int = 20

/** Max Unicode code points allowed for an artifact title (ArtifactsBrowser.tsx:412). */
const val ARTIFACT_TITLE_MAX_CODE_POINTS: Int = 200

/** Kind filter chips in RN order (ArtifactsBrowser.tsx:764-767), pairing wire kind with its string resource. */
val ARTIFACT_KIND_FILTERS: List<Pair<String, Int>> = listOf(
    "all" to R.string.common_all,
    "html" to R.string.artifacts_kind_html,
    "markdown" to R.string.artifacts_kind_markdown,
    "svg" to R.string.artifacts_kind_svg,
    "mermaid" to R.string.artifacts_kind_mermaid,
    "chart_json" to R.string.artifacts_kind_chart,
    "code" to R.string.artifacts_kind_code,
)

/** Save-file extension map by artifact kind (ArtifactsBrowser.tsx:112). */
val ARTIFACT_FILE_EXTENSIONS: Map<String, String> = mapOf(
    "html" to "html",
    "markdown" to "md",
    "svg" to "svg",
    "mermaid" to "mmd",
    "chart_json" to "json",
    "code" to "txt",
)

private val CONTROL_CHAR_REGEX = Regex("[\\u0000-\\u001F\\u007F-\\u009F]")

/** RN `ArtifactListGroups` (artifactsModel.ts:57-62). */
data class ArtifactListGroups(
    val pinned: List<ArtifactRecord>,
    val recent: List<ArtifactRecord>,
)

/**
 * Splits the list into Pinned and Recent, filtered by title substring and optional kind
 * (RN `groupArtifacts`, artifactsModel.ts:68-82).
 */
fun groupArtifacts(
    records: List<ArtifactRecord>,
    pinnedIds: Set<String>,
    query: String,
    kind: String = "all",
): ArtifactListGroups {
    val needle = query.trim().lowercase(Locale.ROOT)
    val matching = records
        .filter { needle.isEmpty() || it.title.lowercase(Locale.ROOT).contains(needle) }
        .filter { kind == "all" || it.kind == kind }
        .sortedWith(
            Comparator { a, b ->
                val byUpdated = b.updatedAtMs.compareTo(a.updatedAtMs)
                if (byUpdated != 0) {
                    byUpdated
                } else {
                    val byLower = a.title.lowercase(Locale.ROOT).compareTo(b.title.lowercase(Locale.ROOT))
                    if (byLower != 0) byLower else a.title.compareTo(b.title)
                }
            },
        )
    val isPinned: (ArtifactRecord) -> Boolean = { r ->
        (r.pinnedCount ?: 0) > 0 || (r.pinnedCount == null && r.artifactId in pinnedIds)
    }
    return ArtifactListGroups(
        pinned = matching.filter(isPinned),
        recent = matching.filterNot(isPinned),
    )
}

/** RN `hasPinnedVersion` (artifactsModel.ts:84-86). */
fun hasPinnedVersion(detail: ArtifactDetail): Boolean =
    detail.versions.any { it.pinned }

/** The version a viewer opens: the asked one when it still exists, else the newest (artifactsModel.ts:89-99). */
fun selectVersion(
    versions: List<ArtifactVersionRecord>,
    wanted: Int?,
): ArtifactVersionRecord? {
    if (wanted != null) {
        val hit = versions.firstOrNull { it.version == wanted }
        if (hit != null) return hit
    }
    return versions.maxByOrNull { it.version }
}

/** Where shown text came from. Cached text is never presented as live (artifactsModel.ts:102-105). */
sealed interface ArtifactSource {
    data object Live : ArtifactSource
    data class Cached(val savedAtMs: Long) : ArtifactSource
    data object Unavailable : ArtifactSource
}

/** RN `artifactSource` (artifactsModel.ts:107-115). */
fun artifactSource(
    connected: Boolean,
    liveLoaded: Boolean,
    cachedSavedAtMs: Long?,
): ArtifactSource = when {
    connected && liveLoaded -> ArtifactSource.Live
    cachedSavedAtMs != null -> ArtifactSource.Cached(cachedSavedAtMs)
    else -> ArtifactSource.Unavailable
}

/** How the viewer shows a kind (RN `ArtifactViewer`, artifactsModel.ts:118). */
enum class ArtifactViewerKind {
    SANDBOXED_HTML,
    CHART,
    MARKDOWN,
    MERMAID,
    SOURCE,
}

/** RN `viewerFor` (artifactsModel.ts:120-132). */
fun viewerFor(kind: String): ArtifactViewerKind = when (kind) {
    "html", "svg" -> ArtifactViewerKind.SANDBOXED_HTML
    "chart_json" -> ArtifactViewerKind.CHART
    "markdown" -> ArtifactViewerKind.MARKDOWN
    "mermaid" -> ArtifactViewerKind.MERMAID
    else -> ArtifactViewerKind.SOURCE
}

/** The document the sandbox renders: an SVG is wrapped in a page, HTML runs as written (artifactsModel.ts:135-140). */
fun sandboxDocument(kind: String, text: String): String =
    if (kind == "svg") {
        "<!doctype html><html><body style=\"margin:0;display:flex;justify-content:center\">$text</body></html>"
    } else {
        text
    }

/** Material icon choice corresponding to RN `artifactSymbol` (artifactsModel.ts:142-157). */
fun artifactIcon(kind: String): ImageVector = when (kind) {
    "html" -> Icons.Rounded.Language
    "markdown" -> Icons.Rounded.Description
    "svg" -> Icons.Rounded.Image
    "mermaid" -> Icons.Rounded.AccountTree
    "chart_json" -> Icons.Rounded.BarChart
    else -> Icons.Rounded.Code
}

/** RN `artifactLanguage` routed through Rust Wave-2 `artifact_resolve_export_spec`. */
fun artifactLanguage(kind: String, title: String): String =
    RustWave2ArtifactsAdapter.resolveExportSpec(title, kind).language

/** RN `artifactLineNumbers` (artifactsModel.ts:166-168). */
fun artifactLineNumbers(text: String): String {
    val lines = text.split("\n")
    return (1..lines.size).joinToString("\n")
}

/** RN `kindLabel` (ArtifactsBrowser.tsx:140-150). */
fun kindLabel(kind: String, strings: ArtifactStrings): String = when (kind) {
    "html" -> strings.kindHtml()
    "markdown" -> strings.kindMarkdown()
    "svg" -> strings.kindSvg()
    "mermaid" -> strings.kindMermaid()
    "chart_json" -> strings.kindChart()
    "code" -> strings.kindCode()
    else -> kind
}

@StringRes
internal fun kindLabelResOrNull(kind: String): Int? = when (kind) {
    "html" -> R.string.artifacts_kind_html
    "markdown" -> R.string.artifacts_kind_markdown
    "svg" -> R.string.artifacts_kind_svg
    "mermaid" -> R.string.artifacts_kind_mermaid
    "chart_json" -> R.string.artifacts_kind_chart
    "code" -> R.string.artifacts_kind_code
    else -> null
}

enum class PinAction {
    PIN,
    UNPIN,
}

enum class PinDisableReason {
    LIMIT,
    OFFLINE,
}

/** RN `@goat2/client` `ArtifactPinToggle` (packages/goat2-client/src/artifactPins.ts:8-11). */
data class PinToggle(
    val action: PinAction,
    val disabled: Boolean,
    val reason: PinDisableReason? = null,
)

/**
 * What the pin control of one version does: unpin a pinned one, pin another unless the cap is reached
 * (RN `artifactPinToggle`, packages/goat2-client/src/artifactPins.ts:14-27).
 */
fun pinToggle(
    versions: List<ArtifactVersionRecord>,
    version: Int,
    connected: Boolean,
): PinToggle {
    val pinned = versions.firstOrNull { it.version == version }?.pinned == true
    if (!connected) {
        return PinToggle(
            action = if (pinned) PinAction.UNPIN else PinAction.PIN,
            disabled = true,
            reason = PinDisableReason.OFFLINE,
        )
    }
    if (pinned) {
        return PinToggle(action = PinAction.UNPIN, disabled = false)
    }
    return if (versions.count { it.pinned } >= ARTIFACT_MAX_PINNED_VERSIONS) {
        PinToggle(action = PinAction.PIN, disabled = true, reason = PinDisableReason.LIMIT)
    } else {
        PinToggle(action = PinAction.PIN, disabled = false)
    }
}

/**
 * Validates and trims a renamed artifact title: 1..200 Unicode code points, no C0/C1 control characters
 * (RN `performRename`, ArtifactsBrowser.tsx:411-412). Returns the trimmed title if valid, else null.
 */
fun validateArtifactTitle(rawTitle: String): String? {
    val trimmed = rawTitle.trim()
    if (trimmed.isEmpty()) return null
    if (trimmed.codePointCount(0, trimmed.length) > ARTIFACT_TITLE_MAX_CODE_POINTS) return null
    if (CONTROL_CHAR_REGEX.containsMatchIn(trimmed)) return null
    return trimmed
}

/** File extension for Save file (routed via Rust Wave-2 export spec). */
fun artifactFileExtension(kind: String): String =
    ARTIFACT_FILE_EXTENSIONS[kind] ?: "txt"

/** MIME type paired with [artifactFileExtension] for Android share sheet exports. */
fun artifactMimeType(kind: String): String =
    RustWave2ArtifactsAdapter.resolveExportSpec("artifact", kind).mimeType

/** Export filename following RN `saveArtifactFile` (ArtifactsBrowser.tsx:112-114). */
fun artifactExportFileName(artifact: ArtifactRecord): String {
    val spec = RustWave2ArtifactsAdapter.resolveExportSpec(artifact.title, artifact.kind)
    val extension = artifactFileExtension(artifact.kind)
    return if (artifact.kind == "code" && spec.extension != extension) {
        spec.filename.substringBeforeLast('.') + ".$extension"
    } else {
        spec.filename
    }
}

/** Formats epoch milliseconds using the device's default date+time locale format. */
fun formatArtifactTimestamp(epochMs: Long): String =
    DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(epochMs))

/** Short source label used in list rows (ArtifactsBrowser.tsx:184). */
fun artifactSourceShortLabel(source: ArtifactSource, strings: ArtifactStrings): String = when (source) {
    ArtifactSource.Live -> strings.sourceLive()
    is ArtifactSource.Cached -> strings.sourceCached()
    ArtifactSource.Unavailable -> strings.sourceUnavailable()
}

/** Full source badge label (ArtifactsBrowser.tsx:120-125). */
fun artifactSourceBadgeLabel(
    source: ArtifactSource,
    strings: ArtifactStrings,
    formatTime: (Long) -> String = ::formatArtifactTimestamp,
): String = when (source) {
    ArtifactSource.Live -> strings.sourceLive()
    is ArtifactSource.Cached -> strings.sourceCachedAt(formatTime(source.savedAtMs))
    ArtifactSource.Unavailable -> strings.sourceUnavailable()
}

/** Row subtitle matching RN `ArtifactRow` (ArtifactsBrowser.tsx:181-185). */
fun artifactRowSubtitle(record: ArtifactRecord, source: ArtifactSource, strings: ArtifactStrings): String =
    strings.rowSubtitle(record.latestVersion, kindLabel(record.kind, strings), artifactSourceShortLabel(source, strings))

/** Viewer metadata version line matching RN `ScopedArtifacts` (ArtifactsBrowser.tsx:582). */
fun artifactVersionSummaryLine(
    version: Int,
    versionCount: Int,
    latestVersion: Int,
    machineLabel: String,
    strings: ArtifactStrings,
): String {
    val versionOf = strings.versionOf(version, versionCount)
    // A blank [machineLabel] leaves the machine out: the header names it already, or there is no name to show.
    if (machineLabel.isBlank()) return if (version == latestVersion) strings.versionSummary(versionOf, strings.latest()) else versionOf
    return if (version == latestVersion) {
        strings.versionSummaryLatest(versionOf, strings.latest(), machineLabel)
    } else {
        strings.versionSummary(versionOf, machineLabel)
    }
}

/** How a version was made (the host's open `ArtifactChange` enum, goat2-contracts artifact.rs), in words for the person. */
enum class ArtifactVersionChange { CREATE, PATCH, REPLACE, RESTORE, UPDATE, RENAME, OTHER }

/** Maps the wire word of a version's change; a word this app does not know yet is [ArtifactVersionChange.OTHER]. */
fun artifactVersionChange(change: String): ArtifactVersionChange = when (change.trim().lowercase()) {
    "create" -> ArtifactVersionChange.CREATE
    "patch" -> ArtifactVersionChange.PATCH
    "replace" -> ArtifactVersionChange.REPLACE
    "restore" -> ArtifactVersionChange.RESTORE
    "update" -> ArtifactVersionChange.UPDATE
    "rename" -> ArtifactVersionChange.RENAME
    else -> ArtifactVersionChange.OTHER
}

/**
 * The machine name the artifact viewer shows: the one its link carried, else the paired machine's own name. A label that
 * only repeats [environmentId] is no name. Null when nothing names the machine.
 */
fun resolveArtifactMachineName(routeLabel: String?, environmentId: String, knownName: String?): String? {
    fun named(value: String?) = value?.trim()?.takeIf { it.isNotEmpty() && it != environmentId.trim() }
    return named(routeLabel) ?: named(knownName)
}

/** Current version detail line matching RN `ScopedArtifacts` (ArtifactsBrowser.tsx:621-625). */
fun artifactVersionDetailLine(
    version: ArtifactVersionRecord,
    strings: ArtifactStrings,
    formattedDate: String = formatArtifactTimestamp(version.createdAtMs),
): String = strings.versionDetail(version.version, strings.versionChange(artifactVersionChange(version.change)), formattedDate)

/** RN delete confirmation prompt (ArtifactsBrowser.tsx:706). */
fun artifactDeleteConfirmMessage(title: String, versionCount: Int, strings: ArtifactStrings): String =
    strings.deleteConfirm(title, versionCount)

/** RN pin limit error after host refusal (ArtifactsBrowser.tsx:471). */
fun artifactPinLimitErrorMessage(strings: ArtifactStrings): String =
    strings.pinLimitError(ARTIFACT_MAX_PINNED_VERSIONS)

/** RN pin limit helper note (ArtifactsBrowser.tsx:644-646). */
fun artifactPinLimitNoteMessage(strings: ArtifactStrings): String =
    strings.pinLimitNote(ARTIFACT_MAX_PINNED_VERSIONS)

/** RN pin offline helper note (ArtifactsBrowser.tsx:647). */
fun artifactPinOfflineNoteMessage(machineLabel: String, strings: ArtifactStrings): String =
    strings.pinOfflineNote(machineLabel)
