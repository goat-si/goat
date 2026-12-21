package si.goat.mobile.features.threads.agents

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Group
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.threads.ProviderNativeReadOnlyBadge
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadChildKindBadge
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.components.GoatGlyphRenderingMode
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Semantic row tone matching RN `SubagentRowTone` (`threadAgentsPresentation.ts:24`). */
enum class SubagentRowTone {
    WORKING,
    COMPLETED,
    FAILED,
    STOPPED,
}

data class SubagentRowPresentation(
    val title: String,
    val statusLabel: String,
    val tone: SubagentRowTone,
    val elapsedLabel: String?,
    val metadataLine: String?,
    val memoryLimitLine: String?,
    val detail: String?,
    val canOpenThread: Boolean,
)

/**
 * Pure presentation helper mirroring RN `resolveSubagentRowPresentation`, `SubagentRow.tsx`,
 * and `formatDuration` (`orchestrationTiming.ts`).
 */
object ThreadAgentsPresentation {
    fun toneFor(status: SubagentStatus): SubagentRowTone = when {
        status.isActive -> SubagentRowTone.WORKING
        status == SubagentStatus.COMPLETED -> SubagentRowTone.COMPLETED
        status == SubagentStatus.FAILED -> SubagentRowTone.FAILED
        else -> SubagentRowTone.STOPPED
    }

    fun statusLabel(status: SubagentStatus): String = when (status) {
        SubagentStatus.PENDING, SubagentStatus.RUNNING -> "Working"
        SubagentStatus.WAITING -> "Waiting"
        SubagentStatus.IDLE -> "Idle"
        SubagentStatus.COMPLETED -> "Completed"
        SubagentStatus.FAILED -> "Failed"
        SubagentStatus.CANCELLED -> "Cancelled"
        SubagentStatus.INTERRUPTED -> "Interrupted"
    }

    fun toneColor(tone: SubagentRowTone, colors: GoatColorTokens): Color = when (tone) {
        SubagentRowTone.WORKING -> colors.focus
        SubagentRowTone.COMPLETED -> colors.statusOnline
        SubagentRowTone.FAILED -> colors.danger
        SubagentRowTone.STOPPED -> colors.foregroundMuted
    }

    fun elapsedMs(subagent: SubagentEntry, nowMs: Long): Long? {
        val started = subagent.startedAtMs ?: return null
        val end = if (subagent.status.isActive) {
            nowMs
        } else {
            subagent.completedAtMs ?: subagent.updatedAtMs.takeIf { it > 0L } ?: return null
        }
        val delta = end - started
        return delta.takeIf { it > 0L }
    }

    fun formatDuration(durationMs: Long?): String? {
        if (durationMs == null || durationMs <= 0L) return null
        if (durationMs < 1_000L) return "${durationMs}ms"
        val totalSeconds = durationMs / 1_000L
        if (totalSeconds < 60L) return "${totalSeconds}s"
        val minutes = totalSeconds / 60L
        val seconds = totalSeconds % 60L
        if (minutes < 60L) {
            return if (seconds == 0L) "${minutes}m" else "${minutes}m ${seconds}s"
        }
        val hours = minutes / 60L
        val remMinutes = minutes % 60L
        return if (remMinutes == 0L) "${hours}h" else "${hours}h ${remMinutes}m"
    }

    fun metadataLine(subagent: SubagentEntry): String? {
        val parts = listOfNotNull(
            subagent.providerName?.trim()?.takeIf { it.isNotEmpty() },
            subagent.modelLabel?.trim()?.takeIf { it.isNotEmpty() },
            subagent.effortLabel?.trim()?.takeIf { it.isNotEmpty() },
        )
        return parts.takeIf { it.isNotEmpty() }?.joinToString(" · ")
    }

    fun memoryLimitLine(subagent: SubagentEntry): String? {
        val raw = subagent.memoryLimitLabel?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return if (raw.startsWith("Memory limit:", ignoreCase = true)) raw else "Memory limit: $raw"
    }

    fun present(subagent: SubagentEntry, nowMs: Long = System.currentTimeMillis()): SubagentRowPresentation {
        val defaultTitle = if (subagent.childKind == ThreadChildKind.SUBTHREAD) "Subthread" else "Subagent"
        val title = subagent.label.trim().ifEmpty { defaultTitle }
        val tone = toneFor(subagent.status)
        val elapsed = formatDuration(elapsedMs(subagent, nowMs))
        val detail = subagent.detail?.trim()?.takeIf { it.isNotEmpty() }
        val canOpen = !subagent.childThreadId.isNullOrBlank() &&
            !subagent.isProviderNative &&
            (subagent.remoteHost == null || !subagent.childEnvironmentId.isNullOrBlank())
        return SubagentRowPresentation(
            title = title,
            statusLabel = statusLabel(subagent.status),
            tone = tone,
            elapsedLabel = elapsed,
            metadataLine = metadataLine(subagent),
            memoryLimitLine = memoryLimitLine(subagent),
            detail = detail,
            canOpenThread = canOpen,
        )
    }
}

/**
 * Native 1:1 parity `ThreadAgentsSheet` mirroring RN `ThreadAgentsSheet.tsx` + `SubagentRow.tsx`
 * (`ThreadAgents--two-finished-agents.png`):
 * - Centered bold "Agents" title + circular bordered `X` close button.
 * - Flat hairline-separated rows with leading 8dp status dot, title · status + right-aligned
 *   tabular duration, provider glyph + `Provider · Model`, `Memory limit: ...`, and 3-line detail.
 * - Empty state: `"No agents in this turn."`.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ThreadAgentsSheet(
    subagents: List<SubagentEntry>,
    onClose: () -> Unit,
    onOpenChildThread: (String) -> Unit = {},
    onStopSubagent: ((SubagentEntry) -> Unit)? = null,
    nowMs: Long? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    ModalBottomSheet(
        onDismissRequest = onClose,
        modifier = modifier,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = colors.screen,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        ThreadAgentsSheetContent(
            subagents = subagents,
            onClose = onClose,
            onOpenChildThread = onOpenChildThread,
            onStopSubagent = onStopSubagent,
            nowMs = nowMs,
        )
    }
}

@Composable
internal fun ThreadAgentsSheetContent(
    subagents: List<SubagentEntry>,
    onClose: () -> Unit,
    onOpenChildThread: (String) -> Unit = {},
    onOpenEntry: ((SubagentEntry) -> Unit)? = null,
    onStopSubagent: ((SubagentEntry) -> Unit)? = null,
    nowMs: Long? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val sections = remember(subagents) { groupThreadAgentsEntries(subagents) }
    val hasActive = subagents.any { it.status.isActive }
    var liveNowMs by remember { mutableLongStateOf(nowMs ?: System.currentTimeMillis()) }
    LaunchedEffect(hasActive, nowMs) {
        if (nowMs != null) {
            liveNowMs = nowMs
            return@LaunchedEffect
        }
        while (hasActive) {
            liveNowMs = System.currentTimeMillis()
            delay(1_000L)
        }
    }
    val effectiveNowMs = nowMs ?: liveNowMs
    val sheetTitle = stringResource(
        when {
            sections.hasBothKinds -> R.string.thread_agents_sheet_title
            sections.subthreads.isNotEmpty() && sections.subagents.isEmpty() -> R.string.thread_agents_sheet_title_subthreads_only
            else -> R.string.thread_agents_sheet_title_agents_only
        },
    )
    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.screen)
            .padding(bottom = 24.dp),
    ) {
        // Header: centered bold localized title + right circular bordered X close button.
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 52.dp)
                .padding(horizontal = 16.dp),
        ) {
            Text(
                text = sheetTitle,
                fontSize = 18.sp,
                lineHeight = 24.sp,
                fontWeight = FontWeight.SemiBold,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .align(Alignment.Center)
                    .padding(horizontal = 56.dp)
                    .semantics { heading() },
            )
            Surface(
                onClick = onClose,
                shape = CircleShape,
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                shadowElevation = 1.dp,
                modifier = Modifier
                    .align(Alignment.CenterEnd)
                    .size(GoatTokens.MinTouchTarget),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = Icons.Rounded.Close,
                        contentDescription = stringResource(R.string.thread_agents_sheet_close),
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
        }

        if (sections.isEmpty) {
            Text(
                text = stringResource(R.string.thread_agents_sheet_empty),
                fontSize = 14.sp,
                lineHeight = 20.sp,
                color = colors.foregroundMuted,
                textAlign = TextAlign.Center,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 24.dp, vertical = 28.dp),
            )
        } else {
            val openActionFor: (SubagentEntry, SubagentRowPresentation) -> (() -> Unit)? = { entry, pres ->
                val childId = entry.childThreadId?.takeIf { pres.canOpenThread }
                if (childId != null) {
                    {
                        if (onOpenEntry != null) onOpenEntry(entry) else onOpenChildThread(childId)
                    }
                } else {
                    null
                }
            }
            LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 460.dp)
                    .padding(horizontal = 20.dp),
            ) {
                if (sections.subagents.isNotEmpty()) {
                    item(key = "section-subagents") {
                        ThreadAgentsSectionHeader(
                            title = stringResource(R.string.thread_agents_section_subagents, sections.subagents.size),
                        )
                    }
                    items(sections.subagents, key = { "subagent:${it.id}" }) { subagent ->
                        val presentation = ThreadAgentsPresentation.present(subagent, effectiveNowMs)
                        Column(modifier = Modifier.fillMaxWidth()) {
                            ThreadAgentRow(
                                subagent = subagent,
                                presentation = presentation,
                                onOpen = openActionFor(subagent, presentation),
                                onStop = if (canStopAgentSheetEntry(subagent) && onStopSubagent != null) {
                                    { onStopSubagent(subagent) }
                                } else null,
                            )
                            Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.divider))
                        }
                    }
                }
                if (sections.subthreads.isNotEmpty()) {
                    item(key = "section-subthreads") {
                        ThreadAgentsSectionHeader(
                            title = stringResource(R.string.thread_agents_section_subthreads, sections.subthreads.size),
                            topPadding = if (sections.subagents.isNotEmpty()) 12.dp else 4.dp,
                        )
                    }
                    items(sections.subthreads, key = { "subthread:${it.id}" }) { subthread ->
                        val presentation = ThreadAgentsPresentation.present(subthread, effectiveNowMs)
                        Column(modifier = Modifier.fillMaxWidth()) {
                            ThreadAgentRow(
                                subagent = subthread,
                                presentation = presentation,
                                onOpen = openActionFor(subthread, presentation),
                                onStop = if (canStopAgentSheetEntry(subthread) && onStopSubagent != null) {
                                    { onStopSubagent(subthread) }
                                } else null,
                            )
                            Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.divider))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ThreadAgentsSectionHeader(
    title: String,
    topPadding: androidx.compose.ui.unit.Dp = 4.dp,
) {
    val colors = GoatTheme.colors
    Text(
        text = title,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.SemiBold,
        color = colors.foregroundTertiary,
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = topPadding, bottom = 4.dp)
            .semantics { heading() },
    )
}

@Composable
private fun ThreadAgentRow(
    subagent: SubagentEntry,
    presentation: SubagentRowPresentation,
    onOpen: (() -> Unit)?,
    onStop: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val toneColor = ThreadAgentsPresentation.toneColor(presentation.tone, colors)
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val rowModifier = if (onOpen != null) {
            Modifier
                .weight(1f)
                .clickable(
                    role = Role.Button,
                    onClickLabel = "Opens this agent's thread",
                    onClick = onOpen,
                )
                .padding(vertical = 14.dp)
        } else {
            Modifier
                .weight(1f)
                .padding(vertical = 14.dp)
        }
        Row(
            modifier = rowModifier,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.Top,
        ) {
            // Leading 8dp status dot vertically centered on the first 20dp line.
            Box(
                modifier = Modifier.height(20.dp),
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    modifier = Modifier
                        .size(8.dp)
                        .clip(CircleShape)
                        .background(toneColor),
                )
            }

            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                // Line 1: Bold title · colored status label + right-aligned tabular elapsed + optional chevron.
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier.weight(1f),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = presentation.title,
                            fontSize = 14.sp,
                            lineHeight = 20.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        Text(
                            text = "·",
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            color = colors.foregroundMuted,
                        )
                        Text(
                            text = localizedSubagentStatus(subagent.status),
                            fontSize = 12.sp,
                            lineHeight = 17.sp,
                            fontWeight = FontWeight.Medium,
                            color = toneColor,
                            maxLines = 1,
                        )
                    }
                    presentation.elapsedLabel?.let { elapsed ->
                        Text(
                            text = elapsed,
                            style = GoatTokens.TabularNumericStyle,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                    if (onOpen != null) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                            contentDescription = null,
                            tint = colors.foregroundTertiary,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }

                // Kind + read-only + remote host badge strip (consistent with Threads List & TurnThreadCards).
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    ThreadChildKindBadge(kind = subagent.childKind, colors = colors)
                    if (subagent.isProviderNative && subagent.childThreadId.isNullOrBlank()) {
                        ProviderNativeReadOnlyBadge(colors = colors)
                    }
                    if (!subagent.remoteHost.isNullOrBlank()) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(3.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Computer,
                                contentDescription = null,
                                tint = colors.foregroundTertiary,
                                modifier = Modifier.size(12.dp),
                            )
                            Text(
                                text = subagent.remoteHost,
                                fontSize = 12.sp,
                                lineHeight = 17.sp,
                                color = colors.foregroundTertiary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }

                // Line 2: Provider glyph + "Provider · Model" + optional workspace/branch label.
                if (presentation.metadataLine != null || !subagent.workspaceLabel.isNullOrBlank()) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        if (!subagent.providerName.isNullOrBlank()) {
                            GoatProviderGlyph(
                                provider = subagent.providerName,
                                modelId = subagent.modelLabel,
                                size = 12.dp,
                                renderingMode = GoatGlyphRenderingMode.MONOCHROME,
                                tint = colors.foregroundMuted,
                            )
                        } else {
                            Icon(
                                imageVector = Icons.Outlined.Group,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(12.dp),
                            )
                        }
                        if (presentation.metadataLine != null) {
                            Text(
                                text = presentation.metadataLine,
                                fontSize = 12.sp,
                                lineHeight = 16.sp,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                        }
                        if (!subagent.workspaceLabel.isNullOrBlank()) {
                            Text(
                                text = "·",
                                fontSize = 12.sp,
                                lineHeight = 16.sp,
                                color = colors.foregroundMuted,
                            )
                            Icon(
                                imageVector = if (subagent.workspaceBranch) Icons.Rounded.AccountTree else Icons.Outlined.Folder,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(12.dp),
                            )
                            Text(
                                text = subagent.workspaceLabel,
                                fontSize = 12.sp,
                                lineHeight = 16.sp,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }

                // Line 3: Memory limit line (e.g. "Memory limit: none").
                presentation.memoryLimitLine?.let { limit ->
                    Text(
                        text = limit,
                        fontSize = 12.sp,
                        lineHeight = 16.sp,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                // Line 4: Progress/result detail, or read-only provider-native hint when no detail is present.
                val detailText = presentation.detail
                    ?: if (subagent.isProviderNative && subagent.childThreadId.isNullOrBlank()) {
                        stringResource(R.string.thread_agents_native_hint)
                    } else {
                        null
                    }
                detailText?.let { text ->
                    Text(
                        text = text,
                        fontSize = 12.sp,
                        lineHeight = 17.sp,
                        color = if (presentation.tone == SubagentRowTone.FAILED) colors.danger else colors.foregroundMuted,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }

        if (onStop != null) {
            Spacer(modifier = Modifier.size(4.dp))
            IconButton(
                onClick = onStop,
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = "Stop ${presentation.title}" },
            ) {
                Icon(
                    imageVector = Icons.Rounded.Stop,
                    contentDescription = null,
                    tint = colors.danger,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

@Composable
private fun localizedSubagentStatus(status: SubagentStatus): String = when (status) {
    SubagentStatus.PENDING, SubagentStatus.RUNNING -> stringResource(R.string.thread_row_working)
    SubagentStatus.WAITING -> stringResource(R.string.thread_row_waiting)
    SubagentStatus.IDLE -> stringResource(R.string.turn_thread_card_status_idle)
    SubagentStatus.COMPLETED -> stringResource(R.string.turn_thread_card_status_done)
    SubagentStatus.FAILED -> stringResource(R.string.thread_row_failed)
    SubagentStatus.CANCELLED, SubagentStatus.INTERRUPTED -> ThreadAgentsPresentation.statusLabel(status)
}

/**
 * Registers the `GoatRouteName.ThreadAgents` sheet destination when backed by a live subagent
 * roster stream (`ThreadAgentsSheet.tsx`). Navigating to a child thread replaces this leaf sheet
 * on the workspace stack.
 */
fun GoatDestinationRegistry.registerThreadAgentsDestination(
    subagentsFor: (GoatThreadRef) -> StateFlow<List<SubagentEntry>>,
    onStopSubagent: ((GoatThreadRef, SubagentEntry) -> Unit)? = null,
) {
    register(GoatRouteName.ThreadAgents) { route ->
        val agentsRoute = route as GoatRoute.ThreadAgents
        val navigator = LocalGoatNavigator.current
        val subagents by subagentsFor(agentsRoute.ref).collectAsStateWithLifecycle()
        ThreadAgentsSheetContent(
            subagents = subagents,
            onClose = { navigator.goBack() },
            onOpenChildThread = { childThreadId ->
                navigator.goBack()
                navigator.navigate(
                    GoatRoute.Thread(
                        GoatThreadTarget.Existing(
                            GoatThreadRef(agentsRoute.ref.environmentId, childThreadId),
                        ),
                    ),
                )
            },
            onOpenEntry = { entry ->
                val childId = entry.childThreadId?.takeIf { it.isNotBlank() } ?: return@ThreadAgentsSheetContent
                val targetEnv = entry.childEnvironmentId?.takeIf { it.isNotBlank() } ?: agentsRoute.ref.environmentId
                navigator.goBack()
                navigator.navigate(
                    GoatRoute.Thread(
                        GoatThreadTarget.Existing(GoatThreadRef(targetEnv, childId)),
                    ),
                )
            },
            onStopSubagent = onStopSubagent?.let { stop ->
                { entry ->
                    if (canStopAgentSheetEntry(entry)) stop(agentsRoute.ref, entry)
                }
            },
        )
    }
}
