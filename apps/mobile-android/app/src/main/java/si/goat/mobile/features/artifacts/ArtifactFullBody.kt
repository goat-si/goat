package si.goat.mobile.features.artifacts

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.richcontent.Wave2LiveHtmlRenderMode
import si.goat.mobile.features.richcontent.livehtml.LONG_SOURCE_CHARS
import si.goat.mobile.features.richcontent.livehtml.LiveVisualDocument
import si.goat.mobile.features.richcontent.livehtml.LongSourceText

/** What takes all the space between the viewer's two bars and scrolls by itself. */
internal sealed interface ArtifactFullBody {
    data object Opening : ArtifactFullBody
    /** [document] is what [html] is loaded as when it is a document of its own. Otherwise it is a fragment and needs GOAT's styles. */
    data class Page(val html: String, val document: Wave2LiveHtmlRenderMode?) : ArtifactFullBody
    data class Source(val text: String) : ArtifactFullBody
}

/** The full body for this state, or null when the viewer shows its details with the content below them. */
internal fun artifactFullBody(kind: String, mode: ArtifactViewerKind, showSource: Boolean, text: ArtifactTextState): ArtifactFullBody? {
    val source = showSource || mode == ArtifactViewerKind.SOURCE
    return when {
        text is ArtifactTextState.Ready && source -> text.text.takeIf { it.length > LONG_SOURCE_CHARS }?.let(ArtifactFullBody::Source)
        source || mode != ArtifactViewerKind.SANDBOXED_HTML -> null
        text is ArtifactTextState.Ready -> artifactPreview(kind, text.text)
        text is ArtifactTextState.Loading -> ArtifactFullBody.Opening
        else -> null
    }
}

@Composable
internal fun rememberArtifactFullBody(viewer: ArtifactViewerState?, mode: ArtifactViewerKind, showSource: Boolean): ArtifactFullBody? =
    remember(viewer?.artifact?.kind, viewer?.text, mode, showSource) {
        viewer?.let { artifactFullBody(it.artifact.kind, mode, showSource, it.text) }
    }

/** One line for what the details above the content say otherwise: a saved copy, the version and the computer. */
internal fun artifactFullBodySubtitle(viewer: ArtifactViewerState, versionCount: Int, machineLabel: String, strings: ArtifactStrings): String {
    val saved = (viewer.text as? ArtifactTextState.Ready)?.source as? ArtifactSource.Cached
    val version = artifactVersionSummaryLine(
        version = viewer.version ?: viewer.artifact.latestVersion,
        versionCount = versionCount,
        latestVersion = viewer.artifact.latestVersion,
        machineLabel = machineLabel,
        strings = strings,
    )
    return listOfNotNull(saved?.let { artifactSourceBadgeLabel(it, strings) }, version).joinToString(" · ")
}

@Composable
internal fun ArtifactFullBodyView(body: ArtifactFullBody, versionId: String, title: String, modifier: Modifier = Modifier) {
    when (body) {
        ArtifactFullBody.Opening -> Box(modifier, contentAlignment = Alignment.Center) {
            CircularProgressIndicator(color = GoatTheme.colors.foreground, strokeWidth = 2.dp, modifier = Modifier.size(28.dp))
        }
        is ArtifactFullBody.Page ->
            LiveVisualDocument(id = "artifact:$versionId", html = body.html, document = body.document, title = title, modifier = modifier)
        is ArtifactFullBody.Source -> LongSourceText(body.text, modifier)
    }
}
