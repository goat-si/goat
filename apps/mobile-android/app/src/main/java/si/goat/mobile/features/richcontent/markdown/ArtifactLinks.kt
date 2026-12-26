package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.text.AnnotatedString
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.features.artifacts.artifactViewerRoute
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import java.util.concurrent.ConcurrentHashMap

/**
 * A link to an artifact in a message: `goat-artifact://v1/<artifact id>[?version=<n>&host=<node id>]`, the grammar of
 * packages/shared/src/artifactLinks.ts. [version] null shows the latest; [host] null means the message's own machine.
 */
data class ArtifactLink(val artifactId: String, val version: Int?, val host: String?)

private val ARTIFACT_LINK = Regex("""goat-artifact://v1/(art_[0-9a-f]{32})(?:\?([^?#]+))?""")
private val ARTIFACT_VERSION = Regex("[1-9][0-9]{0,8}")
private val ARTIFACT_HOST = Regex("[A-Za-z0-9][A-Za-z0-9._-]{0,255}")

/** The artifact [href] names, or null: an unknown, repeated or malformed part makes it no artifact link. */
fun parseArtifactLinkHref(href: String): ArtifactLink? {
    val match = ARTIFACT_LINK.matchEntire(href) ?: return null
    var version: Int? = null
    var host: String? = null
    val query = match.groups[2]?.value ?: return ArtifactLink(match.groupValues[1], null, null)
    for (part in query.split('&')) {
        val value = part.substringAfter('=', "")
        when (part.substringBefore('=')) {
            "version" -> if (version == null && ARTIFACT_VERSION.matches(value)) version = value.toInt() else return null
            "host" -> if (host == null && ARTIFACT_HOST.matches(value)) host = value else return null
            else -> return null
        }
    }
    return ArtifactLink(match.groupValues[1], version, host)
}

internal fun ArtifactLink.route(environmentId: String): GoatRoute.ArtifactViewer = artifactViewerRoute(environmentId, "", artifactId, version)

/** Opens the artifact in its viewer: on the machine the link names, by the id this phone paired it under, else the message's. */
internal fun GoatNavigator.openArtifactLink(link: ArtifactLink, environmentId: String?): Boolean {
    val machine = link.host?.let { machineOf(it) ?: it } ?: environmentId
    if (machine.isNullOrBlank()) return false
    val route = link.route(machine)
    if (!canDraw(route)) return false
    navigate(route)
    return true
}

/**
 * Titles and kinds of the artifacts this phone has listed or opened. An artifact's id is random and the same everywhere, so
 * no machine is part of the key.
 */
object KnownArtifacts {
    private const val LIMIT = 2_000
    private val names = ConcurrentHashMap<String, Pair<String, String>>()

    fun remember(record: ArtifactRecord) {
        if (names.size >= LIMIT) names.clear()
        names[record.artifactId] = record.title to record.kind
    }

    fun forget(artifactId: String) {
        names.remove(artifactId)
    }

    /** Title to kind, or null for an artifact this phone has not seen. */
    operator fun get(artifactId: String): Pair<String, String>? = names[artifactId]
}

private const val ARTIFACT_CHIP_MARK = '\u0001'

/** What a reference chip draws: its words, and for an artifact its kind ("" while unknown). */
internal data class ReferenceChip(val label: String, val artifactKind: String?, val version: Int? = null)

internal fun decodeReferenceChip(item: String): ReferenceChip =
    item.split(ARTIFACT_CHIP_MARK, limit = 4).takeIf { it.size == 4 && it[0].isEmpty() }
        ?.let { (_, kind, version, label) -> ReferenceChip(label, kind, version.toIntOrNull()) }
        ?: ReferenceChip(item, null)

/** A thread chip's words. A message can hold any character, and one with the mark would read as an artifact's chip. */
internal fun threadChipItem(label: String): String = label.replace("$ARTIFACT_CHIP_MARK", "")

/**
 * Appends an artifact's chip: its own title once this phone knows it, the link's [label] until then. With neither, the
 * chip's label stays blank and the chip draws the localized word for an artifact: its id is no name to show.
 */
internal fun appendArtifactChip(builder: AnnotatedString.Builder, href: String, link: ArtifactLink, label: String) {
    val known = KnownArtifacts[link.artifactId]
    val title = (known?.first ?: label).filterNot { it.isISOControl() }.trim()
    val item = listOf("", known?.second.orEmpty(), link.version?.toString().orEmpty(), title).joinToString("$ARTIFACT_CHIP_MARK")
    builder.pushStringAnnotation(LINK_TAG, href)
    builder.pushStringAnnotation(THREAD_CHIP_TAG, item)
    // An inline content's alternate text may not be empty; U+FFFD is its own default for no words.
    builder.appendInlineContent(THREAD_CHIP_ID_PREFIX + item, title.ifEmpty { "\uFFFD" })
    builder.pop()
    builder.pop()
}
