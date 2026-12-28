package si.goat.mobile.features.threads.detail

import android.net.Uri
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.features.richcontent.rememberMessageLinkHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.NorthEast
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.R
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.core.rpc.TOOL_IMAGE_NAME_PREFIX
import si.goat.mobile.core.rpc.ToolOutputLink
import si.goat.mobile.core.rpc.TurnThreadCreatedTarget
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.list.childThreadPreview
import si.goat.mobile.navigation.GoatDeepLink
import java.net.URLEncoder
import java.util.Locale

private const val MAX_VISIBLE_TURN_THREAD_CARDS = 3
private val COLLAPSIBLE_USER_FOLDED_HEIGHT = 176.dp
private val COLLAPSIBLE_USER_THRESHOLD_HEIGHT = 352.dp

/** Parsed `<standing_instructions version="...">` block (`packages/goat2-client/src/shared/standingInstructions.ts`). */
internal data class StandingInstructionsBlock(
    val text: String,
    val version: String,
)

internal data class SplitStandingInstructionsResult(
    val block: StandingInstructionsBlock?,
    val text: String,
)

internal object StandingInstructionsParser {
    private val OPENING = Regex("""^<standing_instructions version="([0-9a-f]{8})">\n""")
    private const val CLOSING = "\n</standing_instructions>"

    /** FNV-1a over UTF-16 code units matching `standingInstructionsVersion` in TS. */
    fun version(text: String): String {
        var hash = 0x811c9dc5u
        for (i in text.indices) {
            hash = hash xor text[i].code.toUInt()
            hash *= 0x01000193u
        }
        return hash.toString(16).padStart(8, '0')
    }

    fun split(message: String): SplitStandingInstructionsResult {
        val opening = OPENING.find(message) ?: return SplitStandingInstructionsResult(null, message)
        val ver = opening.groupValues[1]
        val contentStart = opening.range.last + 1
        var close = message.indexOf(CLOSING, contentStart)
        while (close != -1) {
            val text = message.substring(contentStart, close)
            val rest = message.substring(close + CLOSING.length)
            if (version(text) == ver && (rest.isEmpty() || rest.startsWith("\n\n"))) {
                val remainder = if (rest.startsWith("\n\n")) rest.substring(2) else ""
                return SplitStandingInstructionsResult(StandingInstructionsBlock(text, ver), remainder)
            }
            close = message.indexOf(CLOSING, close + 1)
        }
        return SplitStandingInstructionsResult(null, message)
    }
}

/** RN `apps/mobile/src/features/threads/standing-instructions-row.tsx:9-39`. */
@Composable
internal fun StandingInstructionsRow(
    block: StandingInstructionsBlock,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var expanded by remember(block.version, block.text) { mutableStateOf(false) }
    val label = stringResource(if (expanded) R.string.b23t_standing_hide else R.string.b23t_standing_show)
    val state = stringResource(if (expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed)
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            modifier = Modifier
                .clip(RoundedCornerShape(6.dp))
                .clickable(role = Role.Button) { expanded = !expanded }
                .padding(vertical = 2.dp, horizontal = 2.dp)
                .semantics(mergeDescendants = true) {
                    contentDescription = label
                    stateDescription = state
                },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = if (expanded) Icons.Rounded.KeyboardArrowDown else Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(14.dp),
            )
            Text(
                text = stringResource(R.string.b23t_standing_title),
                style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium),
                color = colors.foregroundMuted,
            )
            Text(
                text = block.version,
                style = ThreadWorkLogMetrics.NoteStyle,
                color = colors.foregroundTertiary,
            )
        }
        if (expanded) {
            GoatSelectionContainer {
                Text(
                    text = block.text,
                    style = ThreadWorkLogMetrics.ProseNoteStyle,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

/** RN `apps/mobile/src/components/SessionClearedDividerRow.tsx:7-38`. */
internal fun isSessionClearedEntryId(id: String): Boolean =
    id.startsWith("session_cleared:")

@Composable
internal fun SessionClearedDividerRow(
    entryId: String,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val isBotReset = entryId.startsWith("session_cleared:bot_session_reset:")
    val label = stringResource(if (isBotReset) R.string.b23t_bot_reset else R.string.b23t_context_cleared)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp, vertical = 10.dp)
            .semantics(mergeDescendants = true) { contentDescription = label },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        HorizontalDivider(modifier = Modifier.weight(1f), thickness = GoatTokens.BorderWidth, color = colors.divider)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Icon(
                imageVector = Icons.Rounded.Refresh,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(12.dp),
            )
            Text(
                text = label,
                style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium),
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        HorizontalDivider(modifier = Modifier.weight(1f), thickness = GoatTokens.BorderWidth, color = colors.divider)
    }
}

/**
 * Tappable turn diff stat (`± N files +A −D ›`) under assistant replies and on run fold rows
 * (RN `TurnDiffStat.tsx:8-32` & `renderMessageEntry.tsx:639-644`).
 */
@Composable
internal fun TurnDiffStat(
    checkpoint: ThreadFeedCheckpoint,
    onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Unit)?,
    compact: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val fileCountLabel = pluralStringResource(R.plurals.b23t_files, checkpoint.fileCount, checkpoint.fileCount)
    val a11yLabel = stringResource(R.string.b23t_review_diff, fileCountLabel, checkpoint.additions, checkpoint.deletions)
    val clickableModifier = if (onOpenTurnDiff != null) {
        Modifier.clickable(role = Role.Button) { onOpenTurnDiff(checkpoint) }
    } else {
        Modifier
    }
    Row(
        modifier = modifier
            .heightIn(min = 44.dp)
            .clip(RoundedCornerShape(6.dp))
            .then(clickableModifier)
            .padding(horizontal = 6.dp)
            .semantics(mergeDescendants = true) { contentDescription = a11yLabel },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (!compact && checkpoint.fileCount > 0) {
            Text(
                text = "± $fileCountLabel",
                style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium, fontFeatureSettings = "tnum"),
                color = colors.foregroundMuted,
            )
        }
        Text(
            text = "+${checkpoint.additions}",
            style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium, fontFeatureSettings = "tnum"),
            color = colors.diffAddForeground,
        )
        Text(
            text = "\u2212${checkpoint.deletions}",
            style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium, fontFeatureSettings = "tnum"),
            color = colors.diffRemoveForeground,
        )
        if (onOpenTurnDiff != null) {
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(14.dp),
            )
        }
    }
}

/**
 * Enhanced fold row with independently tappable `+A −D ›` (`TurnDiffStat`) and deferred-work
 * loading / retry presentation (RN `renderFeedEntry.tsx:69-103`, `RunFoldButton.tsx:50-95`).
 */
@Composable
internal fun ThreadRunFoldRowWithDiff(
    label: String,
    expanded: Boolean,
    checkpoint: ThreadFeedCheckpoint?,
    deferredLoading: Boolean,
    deferredError: String?,
    onToggle: () -> Unit,
    onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Unit)?,
    onRevert: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val state = stringResource(if (expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed)
    val shown = threadCopy()(label)
    val fullLabel = if (!deferredError.isNullOrBlank()) "$shown · $deferredError" else shown
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = ThreadWorkLogMetrics.TurnFoldHeight),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = ThreadWorkLogMetrics.TurnFoldHeight)
                    .workLogPressable(onTap = onToggle, onLongPress = null)
                    .semantics { stateDescription = state },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = fullLabel,
                    style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium),
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                ThreadDisclosureChevron(expanded, pointsRight = true, size = 15.dp, color = colors.foregroundMuted)
            }
            if (checkpoint != null) {
                TurnDiffStat(
                    checkpoint = checkpoint,
                    onOpenTurnDiff = onOpenTurnDiff,
                    compact = true,
                )
            }
            if (onRevert != null) {
                Text(
                    text = stringResource(R.string.b23t_revert),
                    style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium),
                    color = colors.foregroundMuted,
                    modifier = Modifier
                        .clip(RoundedCornerShape(6.dp))
                        .clickable(role = Role.Button, onClick = onRevert)
                        .padding(horizontal = 6.dp, vertical = 4.dp),
                )
            }
        }
        if (deferredLoading && expanded) {
            Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 6.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                listOf(0.42f, 0.62f, 0.34f).forEach { fraction ->
                    Box(
                        modifier = Modifier
                            .fillMaxWidth(fraction)
                            .height(10.dp)
                            .clip(RoundedCornerShape(5.dp))
                            .background(colors.groupedCard),
                    )
                }
            }
        }
    }
}

/** Resolves a navigable thread key for a `thread_created` item across local and remote machines. */
internal fun resolveTurnThreadOpenId(
    target: TurnThreadCreatedTarget,
    currentEnvironmentId: String?,
    workspace: WorkspaceSnapshot?,
): String {
    val machineHint = target.targetMachineNodeId ?: target.targetMachineName ?: target.targetPeerNodeId
    if (workspace != null) {
        ThreadDeliverySourceResolver.resolve(
            threadId = target.targetThreadId,
            machine = machineHint,
            workspace = workspace,
            currentEnvironmentId = currentEnvironmentId,
        )?.let { return it.targetThreadId }
    }
    val nodeEnv = target.targetMachineNodeId?.takeIf { it.isNotBlank() }
    if (nodeEnv != null) return HostScopedThreadId.format(nodeEnv, target.targetThreadId)
    val peerNode = target.targetPeerNodeId?.takeIf { it.isNotBlank() }
    if (peerNode != null) {
        val remoteEncoded = MobileWireFfi.encodeRemoteThreadId(peerNode, target.targetThreadId)
        val env = currentEnvironmentId?.takeIf { it.isNotBlank() }
        return if (env != null) HostScopedThreadId.format(env, remoteEncoded) else remoteEncoded
    }
    val env = currentEnvironmentId?.takeIf { it.isNotBlank() }
    return if (env != null) HostScopedThreadId.format(env, target.targetThreadId) else target.targetThreadId
}

/** RN `apps/mobile/src/features/threads/TurnThreadCards.tsx:70-227`. */
@Composable
internal fun TurnThreadCards(
    targets: List<TurnThreadCreatedTarget>,
    currentEnvironmentId: String?,
    workspaceFlow: StateFlow<WorkspaceSnapshot>?,
    onOpenThread: ((String) -> Unit)?,
    modifier: Modifier = Modifier,
) {
    if (targets.isEmpty()) return
    val colors = GoatTheme.colors
    val workspace = workspaceFlow?.collectAsStateWithLifecycle()?.value
    val threadsById = remember(workspace) { workspace?.threads?.associateBy { it.id }.orEmpty() }
    var showAll by remember(targets) { mutableStateOf(false) }
    val shown = if (showAll) targets else targets.take(MAX_VISIBLE_TURN_THREAD_CARDS)
    val hidden = targets.size - shown.size
    Column(
        modifier = modifier.fillMaxWidth().padding(top = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        shown.forEach { target ->
            val resolved = remember(target, workspace, currentEnvironmentId) {
                workspace?.let {
                    ThreadDeliverySourceResolver.resolve(
                        threadId = target.targetThreadId,
                        machine = target.targetMachineNodeId ?: target.targetMachineName ?: target.targetPeerNodeId,
                        workspace = it,
                        currentEnvironmentId = currentEnvironmentId,
                    )
                }
            }
            val openId = remember(target, workspace, currentEnvironmentId) {
                resolveTurnThreadOpenId(target, currentEnvironmentId, workspace)
            }
            val summary = threadsById[openId]
            val title = summary?.title?.trim()?.takeIf { it.isNotEmpty() }
                ?: resolved?.title
                ?: target.title
                ?: stringResource(R.string.b23t_another_thread)
            val machineLabel = target.targetMachineName ?: target.targetMachineNodeId
            val started = stringResource(R.string.turn_thread_card_started)
            val detail = childThreadPreview(summary?.lastMessagePreview) ?: if (machineLabel != null) "$machineLabel · $started" else started
            val statusLabel = when {
                summary == null -> null
                summary.needsAttention -> stringResource(R.string.turn_thread_card_status_waiting)
                summary.isRunning -> stringResource(R.string.turn_thread_card_status_working)
                else -> stringResource(R.string.turn_thread_card_status_done)
            }
            val statusColor = when {
                summary?.needsAttention == true -> colors.warning
                summary?.isRunning == true -> colors.attention
                else -> colors.statusOnline
            }
            val openLabel = stringResource(R.string.b23t_open_thread, title)
            val shape = RoundedCornerShape(10.dp)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(shape)
                    .border(BorderStroke(1.dp, colors.border), shape)
                    .then(
                        if (onOpenThread != null) {
                            Modifier.clickable(role = Role.Button) { onOpenThread(openId) }
                        } else {
                            Modifier
                        },
                    )
                    .padding(horizontal = 12.dp, vertical = 8.dp)
                    .semantics(mergeDescendants = true) {
                        contentDescription = openLabel + statusLabel?.let { ", $it" }.orEmpty()
                    },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(32.dp)
                        .clip(RoundedCornerShape(8.dp))
                        .background(colors.groupedCard),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.NorthEast,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        text = title,
                        style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = detail,
                        style = ThreadWorkLogMetrics.NoteStyle,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (statusLabel != null) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                    ) {
                        Box(Modifier.size(6.dp).background(statusColor, CircleShape))
                        Text(
                            text = statusLabel,
                            style = ThreadWorkLogMetrics.NoteStyle,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
        }
        if (hidden > 0) {
            TextButton(onClick = { showAll = true }) {
                Text(stringResource(R.string.turn_thread_card_more, hidden), style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted)
            }
        }
    }
}

/**
 * Single-pass collapsible user message body matching RN `CollapsibleUserMessageBody.tsx:1-75`:
 * folds messages taller than 352dp (`2 * 176dp`) down to 176dp with a bottom gradient fade and a
 * 44dp `"Show full message"` / `"Show less"` toggle.
 */
@Composable
internal fun CollapsibleUserMessageBody(
    itemId: String,
    bubbleColor: Color,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    var expanded by remember(itemId) { mutableStateOf(false) }
    var tallEnough by remember(itemId) { mutableStateOf(false) }
    val measuredTall = remember(itemId) { BooleanArray(1) }
    val collapsed = tallEnough && !expanded
    Column(modifier = modifier) {
        Box(modifier = Modifier.clipToBounds()) {
            Layout(
                content = content,
                modifier = Modifier.onGloballyPositioned {
                    val nextTall = measuredTall[0]
                    if (tallEnough != nextTall) tallEnough = nextTall
                },
            ) { measurables, constraints ->
                val foldedPx = COLLAPSIBLE_USER_FOLDED_HEIGHT.roundToPx()
                val thresholdPx = COLLAPSIBLE_USER_THRESHOLD_HEIGHT.roundToPx()
                val unconstrained = constraints.copy(minWidth = 0, minHeight = 0, maxHeight = Constraints.Infinity)
                val placeables = measurables.map { it.measure(unconstrained) }
                val fullHeight = placeables.maxOfOrNull { it.height } ?: 0
                val isTall = fullHeight >= thresholdPx
                measuredTall[0] = isTall
                val layoutWidth = placeables.maxOfOrNull { it.width } ?: constraints.minWidth
                val layoutHeight = if (isTall && !expanded) minOf(fullHeight, foldedPx) else fullHeight
                layout(layoutWidth.coerceIn(constraints.minWidth, constraints.maxWidth), layoutHeight) {
                    placeables.forEach { it.placeRelative(0, 0) }
                }
            }
            if (collapsed) {
                Box(
                    modifier = Modifier.matchParentSize(),
                    contentAlignment = Alignment.BottomCenter,
                ) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(28.dp)
                            .background(
                                Brush.verticalGradient(listOf(Color.Transparent, bubbleColor)),
                            ),
                    )
                }
            }
        }
        if (tallEnough) {
            val state = stringResource(if (expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed)
            Box(
                modifier = Modifier
                    .padding(top = 4.dp)
                    .heightIn(min = 44.dp)
                    .align(Alignment.End)
                    .clip(RoundedCornerShape(6.dp))
                    .clickable(role = Role.Button) { expanded = !expanded }
                    .padding(horizontal = 4.dp)
                    .semantics { stateDescription = state },
                contentAlignment = Alignment.CenterEnd,
            ) {
                Text(
                    text = stringResource(if (expanded) R.string.b23t_show_less else R.string.b23t_show_full),
                    style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium),
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

/**
 * Pure Kotlin port of RN `UserMessageCopyButton.tsx` & iOS `ThreadPromptLink.swift`: replaces
 * composer context references with labels and produces `goat2://new?prompt=...` within 8,000 chars.
 */
internal object ThreadPromptLink {
    const val MAX_PROMPT_LENGTH = 8_000
    private val CONTEXT_REF_RE = Regex("""(!?)\[([^\[\]\n]{0,512})\]\(((?:t3-context|goat-context)://v1/([a-z][a-z0-9-]{0,39})/([a-zA-Z0-9_-]{1,128}))\)""")
    private val LABEL_BAD_CHARS_RE = Regex("""[\[\]\\\r\n]""")
    private val MULTI_SPACE_RE = Regex("""\s+""")

    fun promptText(text: String): String {
        if (!text.contains("](goat-context://v1/") && !text.contains("](t3-context://v1/")) return text
        return CONTEXT_REF_RE.replace(text) { m ->
            val rawLabel = m.groupValues[2]
            val kind = m.groupValues[4]
            val cleaned = rawLabel.replace(LABEL_BAD_CHARS_RE, " ").replace(MULTI_SPACE_RE, " ").trim().take(200)
            cleaned.ifEmpty { kind }
        }
    }

    fun linkForMessage(text: String, scheme: String = GoatDeepLink.appScheme): String? {
        val prompt = promptText(text)
        if (prompt.isBlank() || prompt.length > MAX_PROMPT_LENGTH) return null
        val encoded = URLEncoder.encode(prompt, "UTF-8").replace("+", "%20")
        return "$scheme://new?prompt=$encoded"
    }
}

/** Renders lazy-fetched images, `screen_cell` screenshots, clickable resource links, and retry button. */
@Composable
internal fun WorkLogOutputLinksAndImages(
    attachments: List<ComposerAttachment>,
    links: List<ToolOutputLink>,
    errorMessage: String? = null,
    onRetry: (() -> Unit)? = null,
    onOpenThread: ((String) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    if (attachments.isEmpty() && links.isEmpty() && errorMessage.isNullOrBlank()) return
    val colors = GoatTheme.colors
    val uriHandler = rememberMessageLinkHandler()
    Column(
        modifier = modifier.fillMaxWidth().padding(start = ThreadWorkLogMetrics.DetailIndent, end = 4.dp, bottom = 6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        // A tool's own images are drawn whole. A screen step can hold many screenshots, so it keeps the small tiles (RN ThreadScreenCellCard.tsx).
        val (toolImages, others) = remember(attachments) { attachments.partition { it.name.startsWith(TOOL_IMAGE_NAME_PREFIX) } }
        if (toolImages.isNotEmpty()) WorkLogOutputImages(toolImages)
        if (others.isNotEmpty()) ThreadAttachmentStrip(others)
        links.forEach { link ->
            Row(
                modifier = Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .background(colors.groupedCard.copy(alpha = 0.6f))
                    .clickable(role = Role.Button) {
                        val lower = link.uri.lowercase(Locale.US)
                        if (lower.startsWith("goat-thread://v1/")) {
                            val tid = link.uri.substringAfter("goat-thread://v1/").trim()
                            if (tid.isNotEmpty()) onOpenThread?.invoke(tid)
                        } else {
                            runCatching { uriHandler.openUri(if (lower.startsWith("file://")) Uri.parse(link.uri).path.orEmpty() else link.uri) }
                        }
                    }
                    .padding(horizontal = 8.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(Icons.Rounded.Link, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
                Text(
                    text = link.name,
                    style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (!errorMessage.isNullOrBlank() && onRetry != null) {
            TextButton(onClick = onRetry) {
                Text(stringResource(R.string.b23t_retry_output), style = ThreadWorkLogMetrics.NoteStyle, color = colors.foreground)
            }
        }
    }
}
