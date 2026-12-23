package si.goat.mobile.features.artifacts

import android.content.Context
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.BookmarkBorder
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.security.MessageDigest
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.chart.ChartJsonParseResult
import si.goat.mobile.features.richcontent.chart.parseChartJson
import si.goat.mobile.features.richcontent.livehtml.ARTIFACT_PREVIEW_MAX_BYTES
import si.goat.mobile.features.richcontent.livehtml.GoatVizThemePayload
import si.goat.mobile.features.richcontent.livehtml.buildLiveVisualBootstrapShell
import si.goat.mobile.features.richcontent.livehtml.createGoatVizThemePayload
import si.goat.mobile.features.richcontent.livehtml.exceedsLiveVisualLimit
import si.goat.mobile.features.richcontent.livehtml.extractHtmlRenderVisualFragment
import si.goat.mobile.features.richcontent.livehtml.isHtmlPage
import si.goat.mobile.features.richcontent.livehtml.loadOfflineChartRuntimeAsset
import si.goat.mobile.features.richcontent.livehtml.mobileHtmlRenderTheme
import si.goat.mobile.features.richcontent.livehtml.needsChartRuntime
import si.goat.mobile.features.richcontent.livehtml.rewriteExternalChartScripts
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

enum class SavableVisualKind(val wireKind: String) { HTML("html"), CHART("chart_json") }

/** One card's save. [text] is what was sent, so that a repeated save can recognise what the first one wrote. */
internal data class VisualSave(val saving: Boolean = false, val artifactId: String? = null, val failed: Boolean = false, val reason: String? = null, val text: String? = null)

/**
 * Saves from cards since the app started. They run on when the card scrolls away, and a card that comes back shows what
 * became of its save.
 */
internal object SavedVisuals {
    private const val MAX = 128
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val saves = mutableStateMapOf<String, VisualSave>()

    fun of(key: String): VisualSave = saves[key] ?: VisualSave()

    fun save(key: String, host: ArtifactParityHost, environmentId: String, title: String, kind: String, threadId: String, build: suspend () -> String) {
        val before = of(key)
        if (before.saving || before.artifactId != null) return
        if (saves.size >= MAX) saves.entries.filterNot { it.value.saving }.forEach { saves.remove(it.key) }
        saves[key] = VisualSave(saving = true, text = before.text)
        scope.launch {
            val text = before.text ?: build()
            saves[key] = VisualSave(saving = true, text = text)
            // The answer of an earlier try can have been lost after the computer saved it.
            val earlier = if (before.text != null) findSaved(host, environmentId, title, kind, text) else null
            saves[key] = if (earlier != null) VisualSave(artifactId = earlier) else {
                when (val result = safeArtifactCall { host.createArtifact(environmentId, title, kind, text, threadId = threadId) }) {
                    is HostCallResult.Success -> VisualSave(artifactId = result.value.artifact.artifactId)
                    is HostCallResult.Failure -> VisualSave(failed = true, reason = result.error.displayMessage, text = text)
                }
            }
        }
    }

    private suspend fun findSaved(host: ArtifactParityHost, environmentId: String, title: String, kind: String, text: String): String? {
        val reader = host as? GoatRichContentHost ?: return null
        val listed = (safeArtifactCall { reader.listArtifacts(environmentId) } as? HostCallResult.Success)?.value?.records.orEmpty()
        return listed.filter { it.title == title && it.kind == kind && it.latestVersion == 1 }.sortedByDescending { it.createdAtMs }.take(3)
            .firstOrNull { (safeArtifactCall { reader.readArtifactText(environmentId, it.artifactId, 1) } as? HostCallResult.Success)?.value?.text == text }
            ?.artifactId
    }

    internal fun clearForTests() = saves.clear()
}

/**
 * A visual or chart card of a reply with "Save as artifact" under it (web SaveAsArtifactButton.tsx). The action shows
 * when the card is final and valid, in a thread whose computer this phone may operate. After saving it opens the artifact.
 */
@Composable
fun SavableVisualCard(
    kind: SavableVisualKind,
    source: String,
    title: String?,
    isFinal: Boolean,
    modifier: Modifier = Modifier,
    card: @Composable () -> Unit,
) {
    val scope = LocalRichContentScope.current
    val parity = scope?.host as? ArtifactParityHost
    val threadId = scope?.threadId?.ifBlank { null }
    val valid = remember(kind, source, isFinal) {
        isFinal && source.isNotBlank() && (kind != SavableVisualKind.CHART || parseChartJson(source, streaming = false) is ChartJsonParseResult.Ok)
    }
    Column(modifier = modifier.fillMaxWidth()) {
        card()
        if (valid && parity != null && threadId != null && scope.canOperateHost) {
            SaveVisualAction(kind, source, title, parity, scope.environmentId, scope.machineLabel, threadId)
        }
    }
}

@Composable
private fun SaveVisualAction(
    kind: SavableVisualKind,
    source: String,
    title: String?,
    host: ArtifactParityHost,
    environmentId: String,
    machineLabel: String,
    threadId: String,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val navigator = LocalGoatNavigator.current
    val key = remember(environmentId, threadId, kind, source) { visualKey(environmentId, threadId, kind, source) }
    val state = SavedVisuals.of(key)
    val saving = state.saving
    val savedId = state.artifactId
    val untitled = stringResource(R.string.b25_a4_art_untitled)
    val failure = if (state.failed) state.reason ?: stringResource(R.string.b25_a4_art_save_failed) else null
    val theme = remember(colors) { createGoatVizThemePayload(mobileHtmlRenderTheme(colors)) }

    fun save() {
        val name = artifactTitleFor(title, untitled)
        val app = context.applicationContext
        SavedVisuals.save(key, host, environmentId, name, kind.wireKind, threadId) {
            if (kind == SavableVisualKind.HTML) withContext(Dispatchers.Default) { standaloneVisualHtml(app, source, name, theme) } else source
        }
    }

    val label = stringResource(
        when {
            saving -> R.string.b25_a4_art_saving
            savedId != null -> R.string.b25_a4_art_open_saved
            else -> R.string.b25_a4_art_save
        },
    )
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        failure?.let {
            Text(
                it,
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
                modifier = Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        Row(
            modifier = Modifier
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clip(RoundedCornerShape(12.dp))
                .clickable(
                    enabled = !saving && (savedId == null || navigator.canOpen(GoatRouteName.ArtifactViewer)),
                    role = Role.Button,
                ) {
                    if (savedId == null) save()
                    else navigator.navigate(artifactViewerRoute(environmentId, machineLabel, savedId))
                }
                .padding(horizontal = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                if (savedId != null) Icons.Rounded.Check else Icons.Rounded.BookmarkBorder,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(16.dp),
            )
            Text(label, style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
        }
    }
}

private fun visualKey(environmentId: String, threadId: String, kind: SavableVisualKind, source: String): String {
    val digest = MessageDigest.getInstance("SHA-256").digest(source.toByteArray(Charsets.UTF_8))
    return listOf(environmentId, threadId, kind.wireKind, digest.joinToString("") { "%02x".format(it) }).joinToString("|")
}

/** A title the host accepts: no control characters and at most [ARTIFACT_TITLE_MAX_CODE_POINTS] characters. */
internal fun artifactTitleFor(title: String?, untitled: String): String {
    val clean = title.orEmpty().filterNot(Char::isISOControl).trim()
    val end = clean.offsetByCodePoints(0, minOf(ARTIFACT_TITLE_MAX_CODE_POINTS, clean.codePointCount(0, clean.length)))
    return clean.substring(0, end).trim().ifEmpty { untitled }
}

internal fun standaloneVisualHtml(context: Context, fragment: String, title: String, theme: GoatVizThemePayload): String =
    standaloneVisualHtml(fragment, title, theme) { loadOfflineChartRuntimeAsset(context) }

/**
 * A live visual as a page of its own: the content policy, theme and styles the card uses, the chart library when the
 * visual needs it, and the visual itself.
 */
internal fun standaloneVisualHtml(fragment: String, title: String, theme: GoatVizThemePayload, chartRuntime: () -> String): String {
    val shellHead = buildLiveVisualBootstrapShell(bridgeSecret = "", initialTheme = theme).substringBefore("</head>")
    val safeTitle = title.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
    val library = if (needsChartRuntime(fragment)) "<script id=\"goat-viz-chart-runtime\">${chartRuntime()}</script>" else ""
    return shellHead.replaceFirst("<head>", "<head><title>$safeTitle</title>") + library +
        "</head><body><div id=\"goat-viz-root\">" + rewriteExternalChartScripts(fragment) + "</div></body></html>"
}

private val WEB_SAVED_VISUAL = Regex("""\(function\(\)\{var p=(\{.*?\});function go\(\)""", RegexOption.DOT_MATCHES_ALL)

/**
 * The html an artifact shows. A page saved from a live visual, here or on the web, carries the card's own frame. This
 * phone draws that frame itself, so only the visual inside is used.
 */
internal fun artifactVisualHtml(kind: String, text: String): String {
    if (kind != "html" || "id=\"goat-viz-root\"" !in text) return sandboxDocument(kind, text)
    val webPatch = WEB_SAVED_VISUAL.find(text)?.groupValues?.get(1)
    if (webPatch != null) runCatching { JSONObject(webPatch).getString("html") }.getOrNull()?.let { return it }
    return extractHtmlRenderVisualFragment(text)
}

/** What the viewer shows for an html or svg artifact, or null when it is over [ARTIFACT_PREVIEW_MAX_BYTES]. */
internal fun artifactPreview(kind: String, text: String): ArtifactFullBody.Page? {
    // An SVG goes into the shell as it is. The page around it in [sandboxDocument] is dropped there.
    val html = if (kind == "svg") text else artifactVisualHtml(kind, text)
    if (exceedsLiveVisualLimit(html, ARTIFACT_PREVIEW_MAX_BYTES)) return null
    // What GOAT had put a frame around was made for its styles, also when it is a whole page.
    return ArtifactFullBody.Page(html, asWritten = kind == "html" && html == text && isHtmlPage(html))
}
