package si.goat.mobile.features.threads.newtask

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.background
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
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.composer.ComposerInlineTokens
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

private val TITLE_WHITESPACE = Regex("""\s+""")
private val TITLE_LINK = Regex("""(?<!!)\[([^\[\]\n]{1,512})]\([^()\s]{1,2048}\)""")

/** The draft as the composer shows it: a mention or a file by its label, without the link behind it. */
private fun withoutLinks(text: String): String {
    if ("](" !in text) return text
    val code = ComposerInlineTokens.codeRanges(text)
    return TITLE_LINK.replace(text) { link ->
        if (code.any { (from, to) -> link.range.first < to && link.range.last >= from }) return@replace link.value
        val target = link.value.substring(link.groups[1]!!.range.last - link.range.first + 3, link.value.length - 1)
        ComposerMentionLinks.labelFor(link.groupValues[1], target)
    }
}

/** RN deriveUnsentThreadTitle (lib/projectThreadStartTurn.ts:91-108, threadTitle.ts normalizeTitleSeed). */
fun newTaskPendingDraftTitle(state: NewTaskDraftState): String {
    val text = withoutLinks(state.text).trim().replace(TITLE_WHITESPACE, " ")
    if (text.isEmpty() && state.attachments.isNotEmpty()) {
        val count = state.attachments.size
        return if (count == 1) "1 attachment" else "$count attachments"
    }
    val title = text.ifEmpty { "New thread" }
    return if (title.length <= 72) title else title.take(69).trimEnd() + "..."
}

/** The row's second line: that it is a draft, its project and its machine. */
fun newTaskPendingDraftSubtitle(state: NewTaskDraftState, catalog: NewTaskCatalog): String {
    val status = when {
        state.isBeingSent -> "Sending"
        state.queued != null -> "Queued"
        state.sent != null -> "May have started"
        state.deliveryError != null -> "Not sent"
        else -> "Draft"
    }
    val ref = state.project ?: return status
    val project = resolveDraftProject(catalog, ref)?.title ?: ref.projectId
    val machine = catalog.environment(ref.environmentId)?.label
    return listOfNotNull(status, project, machine).joinToString(" · ")
}

/** RN openPendingTask for a draft (usePendingTaskListActions.ts:21-39): the saved draft reopens with its text. */
fun GoatNavigator.openPendingDraft(state: NewTaskDraftState): Boolean {
    // A share waits without a project until the person picks one; the draft then asks for it.
    return selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft(state.requestId, state.project?.environmentId, state.project?.projectId, defaultMachine = false))))
}

/** The saved drafts the Threads list shows, newest first; empty when there are none. */
@Composable
fun rememberNewTaskPendingDrafts(coreClient: GoatCoreClient): List<NewTaskDraftState> {
    val flow = rememberNewTaskFlow(coreClient)
    val drafts by flow.store.all.collectAsStateWithLifecycle()
    return remember(drafts) { flow.store.pendingDrafts() }
}

/**
 * RN's pending drafts in the Threads list (HomeRouteScreen.tsx:144-181, pending-new-tasks-model.ts:140-160): every
 * saved new-thread draft with content, newest first, so one left with Back or kept over a restart can be reopened;
 * Discard asks first. Lane A2's Threads list mounts this for [pending] from [rememberNewTaskPendingDrafts].
 */
@Composable
fun NewTaskPendingDraftSection(coreClient: GoatCoreClient, pending: List<NewTaskDraftState>, modifier: Modifier = Modifier) {
    val tr = appCopy()
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val flow = rememberNewTaskFlow(coreClient)
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    var discarding by remember { mutableStateOf<NewTaskDraftState?>(null) }
    if (pending.isNotEmpty()) {
        val draftWord = stringResource(R.string.pr_status_draft)
        val queuedWord = stringResource(R.string.a8_notes_thread_status_queued)
        val newThreadTitle = stringResource(R.string.action_new_thread)
        Column(modifier, verticalArrangement = Arrangement.spacedBy(8.dp)) {
            pending.forEach { draft ->
                val rawTitle = newTaskPendingDraftTitle(draft)
                val title = if (rawTitle == "New thread") newThreadTitle else rawTitle
                val rawSubtitle = newTaskPendingDraftSubtitle(draft, catalog)
                val subtitle = when {
                    rawSubtitle == "Draft" -> draftWord
                    rawSubtitle.startsWith("Draft · ") -> draftWord + rawSubtitle.removePrefix(tr("Draft"))
                    rawSubtitle.startsWith(tr("Queued")) -> queuedWord + rawSubtitle.removePrefix(tr("Queued"))
                    else -> rawSubtitle
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 64.dp)
                        .clip(RoundedCornerShape(GoatTokens.CardRadius))
                        .background(colors.card)
                        .clickable(role = Role.Button) { navigator.openPendingDraft(draft) }
                        .padding(start = 16.dp, top = 10.dp, bottom = 10.dp, end = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(title, style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium), color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    IconButton(onClick = { discarding = draft }, enabled = !draft.isBeingSent, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                        Icon(Icons.Rounded.Close, contentDescription = tr("Discard draft, $title"), tint = colors.foregroundMuted, modifier = Modifier.size(18.dp))
                    }
                }
            }
        }
    }
    discarding?.let { draft ->
        val cancelLabel = stringResource(R.string.bot_roster_cancel)
        val discardLabel = stringResource(R.string.library_rn_bf5602410d695db3)
        NewTaskAlertDialog(
            NewTaskAlert(
                title = tr("Discard draft?"),
                message = tr("“${newTaskPendingDraftTitle(draft)}” will be removed."),
                buttons = listOf(NewTaskAlertButton(cancelLabel), NewTaskAlertButton(discardLabel) { flow.controller.discardDraft(draft.requestId) }),
            ),
        ) { discarding = null }
    }
}
