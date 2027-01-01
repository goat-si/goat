package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerAttachment

private val DeliveryCardRadius = 18.dp

/**
 * Identity-equality holder for `(threads, hosts)` snapshot slices so Compose `distinctUntilChanged`
 * and `remember(...)` comparisons stay O(1) instead of running `List.equals` across 9,639 threads.
 */
@Immutable
private class ThreadsHostsRef(
    val threads: List<ThreadSummary>,
    val hosts: List<HostConnectionSummary>,
) {
    override fun equals(other: Any?): Boolean =
        other is ThreadsHostsRef && threads === other.threads && hosts === other.hosts

    override fun hashCode(): Int =
        31 * System.identityHashCode(threads) + System.identityHashCode(hosts)
}

@Composable
private fun rememberDeliveryThreadsHosts(
    workspaceFlow: StateFlow<WorkspaceSnapshot>?,
    enabled: Boolean,
): ThreadsHostsRef? {
    val sliceFlow = remember(workspaceFlow, enabled) {
        if (!enabled || workspaceFlow == null) {
            null
        } else {
            workspaceFlow
                .map { ThreadsHostsRef(it.threads, it.hosts) }
                .distinctUntilChanged()
        }
    }
    return sliceFlow?.collectAsStateWithLifecycle(
        initialValue = workspaceFlow!!.value.let { ThreadsHostsRef(it.threads, it.hosts) },
    )?.value
}

/**
 * Neutral collapsible card list for `<remote_reports>` frames (RN `RemoteReportCard.tsx` 1:1):
 * resolves real source thread title across machines, makes source title tappable to open the
 * source thread directly, and keeps body/chevron toggling expand/collapse cleanly.
 */
@Composable
internal fun ThreadRemoteReportsCard(
    parsed: ThreadRemoteReportsMessage,
    onCopy: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    workspaceFlow: StateFlow<WorkspaceSnapshot>? = null,
    currentEnvironmentId: String? = null,
    resolveSource: ((threadId: String?, machine: String?) -> ThreadDeliverySourceResolution?)? = null,
    attachments: List<ComposerAttachment> = emptyList(),
    /** Titles the same feed gives the reporting threads, for the ones this phone holds no card of. */
    feedTitles: Map<String, String> = emptyMap(),
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        parsed.reports.forEach { report ->
            ThreadSingleRemoteReportCard(
                report = report,
                onCopy = onCopy,
                onOpenThreadLink = onOpenThreadLink,
                workspaceFlow = workspaceFlow,
                currentEnvironmentId = currentEnvironmentId,
                resolveSource = resolveSource,
                feedTitle = feedTitles[report.threadId],
            )
        }
        if (parsed.outside.isNotBlank()) {
            Text(
                text = parsed.outside,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 4.dp),
            )
        }
        if (attachments.isNotEmpty()) {
            ThreadAttachmentStrip(attachments)
        }
    }
}

@Composable
private fun ThreadSingleRemoteReportCard(
    report: ThreadRemoteReport,
    onCopy: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    workspaceFlow: StateFlow<WorkspaceSnapshot>?,
    currentEnvironmentId: String?,
    resolveSource: ((threadId: String?, machine: String?) -> ThreadDeliverySourceResolution?)?,
    feedTitle: String?,
) {
    val colors = GoatTheme.colors
    var expanded by rememberSaveable(report.id) { mutableStateOf(false) }

    val threadsHosts = rememberDeliveryThreadsHosts(
        workspaceFlow = workspaceFlow,
        enabled = resolveSource == null && !report.threadId.isNullOrBlank(),
    )
    val resolved = remember(
        threadsHosts,
        currentEnvironmentId,
        report.threadId,
        report.machine,
        resolveSource,
    ) {
        resolveSource?.invoke(report.threadId, report.machine)
            ?: threadsHosts?.let {
                ThreadDeliverySourceResolver.resolve(
                    threadId = report.threadId,
                    machine = report.machine,
                    threads = it.threads,
                    hosts = it.hosts,
                    currentEnvironmentId = currentEnvironmentId,
                )
            }
    }
    val openTarget = resolved?.targetThreadId
        ?: report.threadId?.takeIf { it.isNotBlank() && report.machine.isNullOrBlank() }
    val openAction: (() -> Unit)? = if (openTarget != null && onOpenThreadLink != null) {
        { onOpenThreadLink(openTarget) }
    } else {
        null
    }

    val title = when {
        !resolved?.title.isNullOrBlank() -> resolved!!.title!!
        !feedTitle.isNullOrBlank() -> feedTitle
        !report.threadId.isNullOrBlank() -> ThreadRemoteReportsParser.shortThreadIdLabel(report.threadId)
        !report.machine.isNullOrBlank() -> report.machine
        else -> stringResource(R.string.thread_delivery_report)
    }
    val statusLabel = when (report.status) {
        ThreadRemoteReportStatus.COMPLETED -> stringResource(R.string.thread_remote_report_completed)
        ThreadRemoteReportStatus.PROGRESS -> stringResource(R.string.thread_remote_report_in_progress)
        ThreadRemoteReportStatus.NEEDS_INPUT -> stringResource(R.string.thread_remote_report_needs_input)
        ThreadRemoteReportStatus.FAILED -> stringResource(R.string.thread_remote_report_failed)
        ThreadRemoteReportStatus.UNKNOWN -> report.statusText.trim().ifEmpty {
            stringResource(R.string.thread_remote_report_fallback)
        }
    }
    val statusColor: Color = when (report.status) {
        ThreadRemoteReportStatus.COMPLETED -> colors.statusOnline
        ThreadRemoteReportStatus.PROGRESS -> colors.focus
        ThreadRemoteReportStatus.NEEDS_INPUT -> colors.warning
        ThreadRemoteReportStatus.FAILED -> colors.danger
        ThreadRemoteReportStatus.UNKNOWN -> colors.foregroundMuted
    }

    Surface(
        shape = RoundedCornerShape(DeliveryCardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
        modifier = Modifier
            .fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            DeliveryHeader(
                tag = "remote-report",
                id = report.id,
                title = title,
                machine = report.machine,
                status = statusLabel,
                reportColor = statusColor,
                preview = report.preview,
                expanded = expanded,
                onToggle = { expanded = !expanded },
                openLabel = stringResource(R.string.action_open_named, title),
                onOpen = openAction,
            )

            if (expanded) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 14.dp, end = 14.dp, bottom = 12.dp, top = 2.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (report.body.isNotBlank()) {
                        MarkdownMessageBody(
                            markdown = report.body,
                            onCopyCode = onCopy,
                            onOpenThreadLink = onOpenThreadLink,
                            inCardContainer = true,
                        )
                    }
                    if (report.observedByGoat || openAction != null) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            if (report.observedByGoat) {
                                Text(
                                    text = stringResource(R.string.thread_remote_report_observed_by_goat),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                )
                            }
                            if (openAction != null) {
                                Row(
                                    modifier = Modifier
                                        .clip(RoundedCornerShape(6.dp))
                                        .clickable(role = Role.Button, onClick = openAction)
                                        .heightIn(min = GoatTokens.MinTouchTarget),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Text(
                                        text = stringResource(R.string.thread_delivery_open_thread),
                                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium),
                                        color = colors.focus,
                                    )
                                    Icon(
                                        imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                                        contentDescription = null,
                                        tint = colors.focus,
                                        modifier = Modifier.size(12.dp),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/**
 * Neutral collapsible card for cross-thread, bot-routed, watchdog, runtime-note, and decision
 * delivery notices (RN `InternalSystemMessageRow.tsx`): resolves source thread title when available,
 * lets the person tap the source title or expanded footer link to open the source thread, while
 * tapping the preview body or chevron toggles expand/collapse.
 */
@Composable
internal fun ThreadInternalDeliveryCard(
    id: String,
    presentation: ThreadInternalDeliveryPresentation,
    timestampLabel: String,
    attachments: List<ComposerAttachment>,
    onCopy: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    workspaceFlow: StateFlow<WorkspaceSnapshot>? = null,
    currentEnvironmentId: String? = null,
    resolveSource: ((threadId: String?, machine: String?) -> ThreadDeliverySourceResolution?)? = null,
    /** The title the same feed gives the sender, when this phone holds no card of it. */
    feedTitle: String? = null,
    modifier: Modifier = Modifier,
    isChildResult: Boolean = false,
) {
    val colors = GoatTheme.colors
    var expanded by rememberSaveable(id) { mutableStateOf(false) }

    val isCrossThread = presentation.kind == ThreadInternalDeliveryKind.CROSS_THREAD
    val threadsHosts = rememberDeliveryThreadsHosts(
        workspaceFlow = workspaceFlow,
        enabled = isCrossThread && resolveSource == null && !presentation.senderThreadId.isNullOrBlank(),
    )
    val resolved = remember(
        isCrossThread,
        threadsHosts,
        currentEnvironmentId,
        presentation.senderThreadId,
        presentation.senderMachine,
        resolveSource,
    ) {
        if (!isCrossThread) {
            null
        } else {
            resolveSource?.invoke(presentation.senderThreadId, presentation.senderMachine)
                ?: threadsHosts?.let {
                    ThreadDeliverySourceResolver.resolve(
                        threadId = presentation.senderThreadId,
                        machine = presentation.senderMachine,
                        threads = it.threads,
                        hosts = it.hosts,
                        currentEnvironmentId = currentEnvironmentId,
                    )
                }
        }
    }
    val openTarget = resolved?.targetThreadId
        ?: presentation.senderThreadId?.takeIf { it.isNotBlank() && presentation.senderMachine.isNullOrBlank() }
    val openAction: (() -> Unit)? = if (openTarget != null && onOpenThreadLink != null) {
        { onOpenThreadLink(openTarget) }
    } else {
        null
    }

    val noticeIcon = when (presentation.kind) {
        ThreadInternalDeliveryKind.CROSS_THREAD -> null
        ThreadInternalDeliveryKind.WATCHDOG -> Icons.Outlined.WarningAmber
        ThreadInternalDeliveryKind.RUNTIME_NOTE -> Icons.Outlined.Refresh
        ThreadInternalDeliveryKind.REMOTE_REPORTS,
        ThreadInternalDeliveryKind.PR_WATCH,
        ThreadInternalDeliveryKind.BOARD_WAKE,
        ThreadInternalDeliveryKind.DECISION,
        ThreadInternalDeliveryKind.SYSTEM_NOTICE,
        -> Icons.Outlined.Info
    }
    val resolvedSenderDisplay = resolved?.title?.takeIf { it.isNotBlank() }
        ?: feedTitle?.takeIf { it.isNotBlank() }
        ?: presentation.senderLabel?.takeIf { it.isNotBlank() }
        ?: presentation.senderThreadId?.let(ThreadRemoteReportsParser::shortThreadIdLabel)
    val title = when (presentation.kind) {
        ThreadInternalDeliveryKind.CROSS_THREAD -> {
            if (resolvedSenderDisplay != null) {
                stringResource(R.string.thread_delivery_sent_by, resolvedSenderDisplay)
            } else {
                stringResource(R.string.thread_delivery_cross_thread)
            }
        }
        ThreadInternalDeliveryKind.WATCHDOG -> stringResource(R.string.thread_delivery_watchdog)
        ThreadInternalDeliveryKind.RUNTIME_NOTE -> stringResource(R.string.thread_delivery_runtime_note)
        ThreadInternalDeliveryKind.REMOTE_REPORTS -> stringResource(R.string.thread_delivery_report)
        ThreadInternalDeliveryKind.PR_WATCH -> stringResource(R.string.thread_pr_watch_status_other)
        ThreadInternalDeliveryKind.BOARD_WAKE -> stringResource(R.string.thread_board_wake_title)
        ThreadInternalDeliveryKind.DECISION -> stringResource(R.string.thread_delivery_decision)
        ThreadInternalDeliveryKind.SYSTEM_NOTICE -> stringResource(R.string.thread_delivery_system)
    }
    val badge = presentation.watchdogCode?.replace('_', ' ')?.takeIf { it.isNotBlank() }
    val openSourceA11y = stringResource(R.string.action_open_named, resolvedSenderDisplay ?: title)

    Surface(
        shape = RoundedCornerShape(DeliveryCardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            // A child wake can put the outcome in its summary and only the diagnostic in its body.
            val independentSummary = isCrossThread && presentation.summary.isNotBlank() &&
                presentation.body.lineSequence().firstOrNull { it.isNotBlank() }?.trim() != presentation.summary.trim()
            val separateSummary = !isCrossThread || isChildResult || independentSummary
            if (noticeIcon == null) {
                DeliveryHeader(
                    tag = "delivery",
                    id = id,
                    title = title,
                    machine = presentation.senderMachine?.takeUnless { it == resolvedSenderDisplay },
                    status = timestampLabel,
                    preview = if (separateSummary) "" else presentation.summary,
                    expanded = expanded,
                    onToggle = { expanded = !expanded },
                    openLabel = openSourceA11y,
                    onOpen = openAction,
                )
            } else Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = if (!expanded && presentation.summary.isNotBlank()) 2.dp else 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = noticeIcon,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(15.dp),
                )
                Row(
                    modifier = Modifier.weight(1f),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (openAction != null) {
                        Row(
                            modifier = Modifier
                                .weight(1f, fill = false)
                                .clip(RoundedCornerShape(6.dp))
                                .testTag("delivery-open-$id")
                                .clickable(role = Role.Button, onClick = openAction)
                                .semantics { contentDescription = openSourceA11y }
                                .padding(horizontal = 2.dp, vertical = 2.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(
                                text = title,
                                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                            Icon(
                                imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(12.dp),
                            )
                        }
                    } else {
                        Text(
                            text = title,
                            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier
                                .weight(1f, fill = false)
                                .clickable(role = Role.Button) { expanded = !expanded },
                        )
                    }
                    if (badge != null) {
                        DeliveryCapsuleTag(text = badge, color = colors.foregroundMuted)
                    }
                }
                if (timestampLabel.isNotBlank()) {
                    Text(
                        text = timestampLabel,
                        style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
                Box(
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .clip(CircleShape)
                        .testTag("delivery-toggle-$id")
                        .clickable(role = Role.Button) { expanded = !expanded },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }

            if (!expanded && separateSummary && presentation.summary.isNotBlank()) {
                Text(
                    text = presentation.summary,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    maxLines = if (isCrossThread) Int.MAX_VALUE else 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(role = Role.Button) { expanded = true }
                        .then(if (isCrossThread) Modifier.heightIn(min = GoatTokens.MinTouchTarget) else Modifier)
                        .padding(start = 14.dp, end = 14.dp, top = 2.dp, bottom = 10.dp),
                )
            }

            if (expanded) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 14.dp, end = 14.dp, bottom = 12.dp, top = 2.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (independentSummary) {
                        Text(
                            text = presentation.summary,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                    if (presentation.body.isNotBlank()) {
                        MarkdownMessageBody(
                            markdown = presentation.body,
                            onCopyCode = onCopy,
                            onOpenThreadLink = onOpenThreadLink,
                            inCardContainer = true,
                        )
                    }
                    if (attachments.isNotEmpty()) {
                        ThreadAttachmentStrip(attachments)
                    }
                    if (openAction != null) {
                        Row(
                            modifier = Modifier
                                .clip(RoundedCornerShape(6.dp))
                                .clickable(role = Role.Button, onClick = openAction)
                                .heightIn(min = GoatTokens.MinTouchTarget),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(
                                text = stringResource(R.string.thread_delivery_open_thread),
                                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium),
                                color = colors.focus,
                            )
                            Icon(
                                imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                                contentDescription = null,
                                tint = colors.focus,
                                modifier = Modifier.size(12.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun DeliveryHeader(
    tag: String,
    id: String,
    title: String,
    machine: String?,
    status: String,
    preview: String,
    expanded: Boolean,
    onToggle: () -> Unit,
    openLabel: String,
    onOpen: (() -> Unit)?,
    reportColor: Color? = null,
) {
    val colors = GoatTheme.colors
    val state = stringResource(if (expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed)
    val action = stringResource(if (expanded) R.string.rich_details_collapse else R.string.rich_details_expand)
    val summary = preview.takeUnless { expanded || it.isBlank() }
    val computer = machine?.trim()?.takeIf { it.isNotEmpty() && it != title }
    val stacked = LocalDensity.current.fontScale * GoatTheme.textAppearance.textScale >= 1.3f
    val disclosure = Modifier
        .testTag("$tag-toggle-$id")
        .clickable(role = Role.Button, onClickLabel = action, onClick = onToggle)
        .clearAndSetSemantics {
            stateDescription = state
            contentDescription = listOfNotNull(title, status.takeIf { it.isNotBlank() }, computer, summary)
                .joinToString(", ")
        }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 58.dp)
            .then(if (onOpen == null) disclosure else Modifier),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(GoatTokens.MinTouchTarget)
                .then(
                    if (onOpen == null) Modifier else Modifier
                        .testTag("$tag-open-$id")
                        .clickable(role = Role.Button, onClick = onOpen)
                        .clearAndSetSemantics { contentDescription = openLabel },
                ),
            contentAlignment = Alignment.Center,
        ) {
            if (reportColor != null) {
                Box(Modifier.size(GoatLayout.AttentionDotSize).background(reportColor, CircleShape))
            } else {
                Icon(Icons.Outlined.Forum, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp))
            }
        }
        // Only the two full-size controls are focusable. The text offers the same gestures to a finger.
        Column(
            modifier = Modifier.weight(1f).clearAndSetSemantics {}.padding(vertical = 9.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            val noteStyle = ThreadWorkLogMetrics.ProseNoteStyle
            val toggleText = if (onOpen == null) Modifier else Modifier.pointerInput(onToggle) {
                detectTapGestures { onToggle() }
            }
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Row(
                    modifier = Modifier.weight(1f).then(
                        if (onOpen == null) Modifier else Modifier.pointerInput(onOpen) { detectTapGestures { onOpen() } },
                    ),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = title,
                        style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                        maxLines = when {
                            expanded -> Int.MAX_VALUE
                            stacked -> 3
                            else -> 1
                        },
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (onOpen != null) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
                if (!stacked && status.isNotBlank()) {
                    Text(
                        text = status,
                        style = noteStyle.copy(fontWeight = FontWeight.Medium),
                        color = colors.foregroundMuted,
                        modifier = toggleText.padding(start = 6.dp).widthIn(max = 120.dp),
                    )
                }
            }
            if (stacked && status.isNotBlank()) {
                Text(status, modifier = toggleText, style = noteStyle, color = colors.foregroundMuted)
            }
            if (computer != null || (summary != null && !stacked)) {
                Row(Modifier.fillMaxWidth().then(toggleText), verticalAlignment = Alignment.CenterVertically) {
                    if (computer != null) {
                        Text(
                            text = computer,
                            style = noteStyle.copy(fontWeight = FontWeight.Medium),
                            color = colors.foregroundMuted,
                            maxLines = if (expanded || stacked) Int.MAX_VALUE else 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = if (summary == null || stacked) Modifier else Modifier.widthIn(max = 108.dp),
                        )
                    }
                    if (summary != null && !stacked) {
                        if (computer != null) Text("·", Modifier.padding(horizontal = 5.dp), style = noteStyle, color = colors.foregroundMuted)
                        Text(
                            text = summary,
                            style = noteStyle,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            if (stacked && summary != null) {
                Text(
                    text = summary,
                    modifier = Modifier.fillMaxWidth().then(toggleText),
                    style = noteStyle,
                    color = colors.foregroundMuted,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Box(
            modifier = Modifier.size(GoatTokens.MinTouchTarget).then(if (onOpen != null) disclosure else Modifier),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

@Composable
private fun DeliveryCapsuleTag(text: String, color: Color) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .clip(CircleShape)
            .background(colors.groupedCard)
            .padding(horizontal = 7.dp, vertical = 2.dp),
    ) {
        Text(
            text = text,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            fontWeight = FontWeight.Medium,
            color = color,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
