package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.LocalBotLinks
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.markdown.KnownArtifacts
import si.goat.mobile.navigation.LocalGoatNavigator

internal enum class BotArtifactState { READING, KNOWN, GONE }

/** What the cards have learned about their artifacts by reading them from the bot's computer. */
internal object BotArtifactStates {
    private const val LIMIT = 2_000

    /** A card that scrolls away and back does not ask again within this time. */
    private const val FRESH_MS = 60_000L
    private val states = mutableStateMapOf<String, BotArtifactState>()
    private val readAt = HashMap<String, Long>()
    private val reading = HashSet<String>()

    operator fun get(artifactId: String): BotArtifactState? = states[artifactId]

    /**
     * Reads the artifact's own title and kind. A failure other than "not there" changes nothing: the card can still be opened, and the
     * viewer says what is wrong. Call it on the main thread.
     */
    suspend fun read(host: GoatRichContentHost, environmentId: String, artifactId: String, nowMs: Long = System.currentTimeMillis()) {
        val before = states[artifactId]
        // The viewer forgets an artifact it finds deleted, and then the card asks at once.
        val isFresh = before == BotArtifactState.KNOWN && KnownArtifacts[artifactId] != null && nowMs - (readAt[artifactId] ?: 0L) < FRESH_MS
        if (isFresh || !reading.add(artifactId)) return
        if (states.size >= LIMIT) states.clear()
        if (before == null) states[artifactId] = BotArtifactState.READING
        var next = before
        try {
            when (val result = host.getArtifact(environmentId, artifactId)) {
                is HostCallResult.Success -> {
                    KnownArtifacts.remember(result.value.artifact)
                    readAt[artifactId] = nowMs
                    next = BotArtifactState.KNOWN
                }
                is HostCallResult.Failure -> if (result.error.isNotFound) next = BotArtifactState.GONE
            }
        } finally {
            reading.remove(artifactId)
            if (next == null) states.remove(artifactId) else states[artifactId] = next
        }
    }
}

/** An artifact of a bot chat. A link can name another computer than the bot's: drawing it asks that computer nothing, only a tap does. */
@Composable
internal fun GoatBotArtifactCard(entry: GoatBotEntry.Artifact, isOnline: Boolean, onOpen: ((String, Int?) -> Unit)?) {
    val scope = LocalRichContentScope.current
    val links = LocalBotLinks.current
    val navigator = LocalGoatNavigator.current
    // A link names a computer by its mesh id, and this phone knows a paired one by another id.
    val isHere = entry.host == null || (navigator.machineOf(entry.host) ?: entry.host) == scope?.environmentId
    if (isHere && scope != null) {
        LaunchedEffect(entry.artifactId, scope.environmentId, isOnline) {
            if (isOnline) BotArtifactStates.read(scope.host, scope.environmentId, entry.artifactId)
        }
    }
    val href = entry.linkHref
    GoatBotArtifactRow(
        title = entry.title,
        kind = entry.kind,
        artifactId = entry.artifactId,
        isOffline = isHere && !isOnline,
        onClick = when {
            href == null -> onOpen?.let { open -> { open(entry.artifactId, entry.version) } }
            links != null && links.canOpen(href) -> { { links.open(href) } }
            else -> null
        },
    )
}

@Composable
internal fun GoatBotArtifactRow(
    title: String?,
    kind: String?,
    artifactId: String,
    isOffline: Boolean,
    /** Opens the artifact; null leaves the card inert (its viewer is not registered). */
    onClick: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val state = BotArtifactStates[artifactId]
    val isGone = state == BotArtifactState.GONE
    val known = KnownArtifacts[artifactId]
    val word = stringResource(R.string.artifacts_default_title)
    val name = listOf(known?.first, title).firstOrNull { !it.isNullOrBlank() } ?: word
    val shownKind = known?.second ?: kind
    val subtitle = when {
        isGone -> stringResource(R.string.b34_artifact_unavailable)
        shownKind == null && state == BotArtifactState.READING -> stringResource(R.string.common_loading)
        isOffline -> kindLabel(shownKind, word) + " · " + stringResource(R.string.common_offline)
        else -> kindLabel(shownKind, word)
    }
    val open = onClick.takeUnless { isGone }
    val label = if (open != null) stringResource(R.string.action_open_named, name) else name
    Surface(
        onClick = { open?.invoke() },
        enabled = open != null,
        shape = RoundedCornerShape(12.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .widthIn(max = 320.dp)
            .fillMaxWidth()
            .semantics {
                contentDescription = "$label, $subtitle"
                role = Role.Button
            },
    ) {
        Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Surface(shape = RoundedCornerShape(8.dp), color = colors.groupedCard, modifier = Modifier.size(width = 40.dp, height = 48.dp)) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(Icons.Outlined.Description, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp))
                }
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    text = name,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.Medium,
                    color = if (isGone) colors.foregroundMuted else colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            if (open != null) {
                Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp))
            }
        }
    }
}

@Composable
private fun kindLabel(kind: String?, otherwise: String): String = when (kind) {
    "html" -> stringResource(R.string.artifacts_kind_html)
    "markdown" -> stringResource(R.string.artifacts_kind_markdown)
    "svg" -> stringResource(R.string.artifacts_kind_svg)
    "mermaid" -> stringResource(R.string.artifacts_kind_mermaid)
    "chart_json" -> stringResource(R.string.artifacts_kind_chart)
    "code" -> stringResource(R.string.artifacts_kind_code)
    else -> kind ?: otherwise
}
