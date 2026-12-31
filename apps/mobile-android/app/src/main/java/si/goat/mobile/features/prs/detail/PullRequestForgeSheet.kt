package si.goat.mobile.features.prs.detail

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Build
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.Flag
import androidx.compose.material.icons.rounded.Notes
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.git.GitInitPatchStrings
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestForgeActionKind
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestStatus
import si.goat.mobile.features.prs.ui.PullRequestSheetHeader

/** EN/KO copy for the Manage sheet. */
internal object PullRequestForgeStrings {
    private fun pick(locale: Locale, ko: String, en: String) = if (GitInitPatchStrings.isKorean(locale)) ko else en

    fun manage(l: Locale) = pick(l, "관리", "Manage")
    fun manageDetail(l: Locale) =
        pick(l, "베이스 브랜치, 담당자, 마일스톤, 워크플로, 배포, 검사 로그", "Base branch, assignees, milestone, workflows, deployments, check logs")
    fun title(page: PullRequestForgePage, l: Locale) = when (page) {
        PullRequestForgePage.HOME -> manage(l)
        PullRequestForgePage.BASE -> pick(l, "베이스 브랜치", "Base branch")
        PullRequestForgePage.ASSIGNEES -> pick(l, "담당자", "Assignees")
        PullRequestForgePage.MILESTONE -> pick(l, "마일스톤", "Milestone")
        PullRequestForgePage.DEPLOYMENTS -> pick(l, "배포", "Deployments")
        PullRequestForgePage.CHECKS -> pick(l, "검사 로그", "Check logs")
        PullRequestForgePage.CHECK_LOG -> pick(l, "로그", "Log")
        PullRequestForgePage.WORKFLOWS -> PullRequestForgeActionStrings.workflows(l)
        PullRequestForgePage.WORKFLOW_RUN -> PullRequestForgeActionStrings.workflowRun(l)
        PullRequestForgePage.DISPATCH, PullRequestForgePage.DISPATCH_FORM -> PullRequestForgeActionStrings.runWorkflow(l)
    }
    fun empty(page: PullRequestForgePage, l: Locale) = when (page) {
        PullRequestForgePage.BASE -> pick(l, "바꿀 수 있는 브랜치가 없어요", "No other branch to choose")
        PullRequestForgePage.ASSIGNEES -> pick(l, "담당자로 지정할 사람이 없어요", "No one to assign")
        PullRequestForgePage.MILESTONE -> pick(l, "열린 마일스톤이 없어요", "No open milestones")
        PullRequestForgePage.DEPLOYMENTS -> pick(l, "배포가 없어요", "No deployments")
        PullRequestForgePage.WORKFLOWS -> PullRequestForgeActionStrings.noRuns(l)
        PullRequestForgePage.WORKFLOW_RUN -> PullRequestForgeActionStrings.noJobs(l)
        PullRequestForgePage.DISPATCH -> PullRequestForgeActionStrings.noWorkflows(l)
        else -> pick(l, "표시할 로그가 없어요", "No log available")
    }
    fun assigned(l: Locale) = pick(l, "지정됨", "Assigned")
    fun current(l: Locale) = pick(l, "현재", "Current")
    fun clearMilestone(l: Locale) = pick(l, "마일스톤 없음", "No milestone")
    fun search(l: Locale) = pick(l, "검색", "Search")
    fun truncated(l: Locale) = pick(l, "일부만 표시됩니다. 검색해서 찾아보세요.", "Showing part of the list. Search to find more.")
    fun partial(l: Locale) = pick(l, "일부만 표시됩니다.", "Showing part of the list.")
    fun changeBase(l: Locale) = pick(l, "베이스 변경", "Change base")
    fun changeBaseTitle(l: Locale) = pick(l, "베이스 브랜치를 바꿀까요?", "Change the base branch?")
    fun changeBaseBody(from: String, to: String, l: Locale) = pick(
        l, "$from 대신 $to 브랜치에 병합하도록 바뀌고, 변경된 파일 목록도 달라질 수 있어요.",
        "This will merge into $to instead of $from. The changed files can differ.",
    )
    fun openOnProvider(l: Locale) = pick(l, "저장소에서 열기", "Open on provider")
}

/** The pages this person can use on this pull request; empty hides the Manage entry. */
internal fun pullRequestForgePages(state: PullRequestDetailUiState): List<PullRequestForgePage> {
    val pr = state.detail ?: return emptyList()
    if (!state.connected) return emptyList()
    return buildList {
        if (pr.state == PullRequestState.OPEN && state.permissions.canEditChangeRequest) add(PullRequestForgePage.BASE)
        if (state.permissions.canWrite) {
            add(PullRequestForgePage.ASSIGNEES)
            add(PullRequestForgePage.MILESTONE)
        }
        if (pr.capabilities.workflowRuns) add(PullRequestForgePage.WORKFLOWS)
        // Only GitHub reports deployments (WEB V1PullRequestDetailSurface.tsx:653).
        if (pr.provider == "github") add(PullRequestForgePage.DEPLOYMENTS)
        if (pr.checks.any { !it.url.isNullOrBlank() }) add(PullRequestForgePage.CHECKS)
    }
}

/** The Manage sheet: a short list of controls, each opening its own page. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PullRequestForgeSheet(
    holder: PullRequestForgeStateHolder,
    pr: PullRequestDetail,
    pages: List<PullRequestForgePage>,
    onOpenUrl: (String) -> Unit,
    allowed: Set<PullRequestForgeActionKind> = emptySet(),
) {
    val state by holder.uiState.collectAsStateWithLifecycle()
    val page = state.page ?: return
    val locale = forgeLocale()
    val colors = GoatTheme.colors
    ModalBottomSheet(
        onDismissRequest = holder::close,
        modifier = Modifier.clearFocusOnOutsideTouch(),
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = colors.card,
    ) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding()) {
            PullRequestSheetHeader(
                title = PullRequestForgeStrings.title(page, locale),
                subtitle = when (page) {
                    PullRequestForgePage.CHECK_LOG -> state.check?.name
                    PullRequestForgePage.WORKFLOW_RUN -> state.run?.name
                    PullRequestForgePage.DISPATCH_FORM -> state.workflow?.name
                    else -> null
                },
                closeIsBack = page != PullRequestForgePage.HOME,
                onClose = holder::back,
            )
            state.error?.let { message ->
                GoatFeedbackBanner(
                    message = message,
                    isDanger = true,
                    actionLabel = stringResource(R.string.action_retry),
                    onAction = holder::retry,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                )
            }
            if (page == PullRequestForgePage.ASSIGNEES || page == PullRequestForgePage.MILESTONE) {
                GoatSearchField(
                    query = state.query,
                    placeholder = PullRequestForgeStrings.search(locale),
                    onQueryChange = holder::search,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
                )
            }
            LazyColumn(Modifier.fillMaxWidth().heightIn(max = 520.dp)) {
                when (page) {
                    PullRequestForgePage.HOME -> homeRows(pages, pr, locale, holder)
                    PullRequestForgePage.BASE -> baseRows(state, pr, locale, holder)
                    PullRequestForgePage.ASSIGNEES -> assigneeRows(state, locale, holder)
                    PullRequestForgePage.MILESTONE -> milestoneRows(state, locale, holder)
                    PullRequestForgePage.DEPLOYMENTS -> deploymentRows(state, pr, allowed, locale, holder, onOpenUrl)
                    PullRequestForgePage.WORKFLOWS -> workflowRunRows(state, allowed, locale, holder)
                    PullRequestForgePage.WORKFLOW_RUN -> workflowJobRows(state, allowed, locale, holder, onOpenUrl)
                    PullRequestForgePage.DISPATCH -> dispatchWorkflowRows(state, holder)
                    PullRequestForgePage.DISPATCH_FORM -> dispatchFormRows(state, pr, locale, holder)
                    PullRequestForgePage.CHECKS -> checkRows(pr, holder)
                    PullRequestForgePage.CHECK_LOG -> checkLogRows(state, locale, onOpenUrl)
                }
                statusRow(state, page, pr, locale)
            }
        }
    }
    PullRequestWorkflowDialogs(state, pr, locale, holder)
    state.pendingBase?.let { branch ->
        AlertDialog(
            onDismissRequest = holder::cancelBase,
            containerColor = colors.card,
            title = {
                Text(PullRequestForgeStrings.changeBaseTitle(locale), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            },
            text = {
                Text(
                    PullRequestForgeStrings.changeBaseBody(pr.baseBranch, branch, locale),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(onClick = holder::confirmBase) { Text(PullRequestForgeStrings.changeBase(locale), color = colors.foreground) }
            },
            dismissButton = {
                TextButton(onClick = holder::cancelBase) { Text(stringResource(R.string.action_cancel), color = colors.foregroundMuted) }
            },
        )
    }
}

private fun LazyListScope.homeRows(
    pages: List<PullRequestForgePage>,
    pr: PullRequestDetail,
    locale: Locale,
    holder: PullRequestForgeStateHolder,
) = items(pages, key = { "page:${it.name}" }) { target ->
    PullRequestCardRow(
        title = PullRequestForgeStrings.title(target, locale),
        icon = when (target) {
            PullRequestForgePage.BASE -> Icons.AutoMirrored.Rounded.CallSplit
            PullRequestForgePage.ASSIGNEES -> Icons.Rounded.Person
            PullRequestForgePage.MILESTONE -> Icons.Rounded.Flag
            PullRequestForgePage.DEPLOYMENTS -> Icons.Rounded.Cloud
            PullRequestForgePage.WORKFLOWS -> Icons.Rounded.Build
            else -> Icons.Rounded.Notes
        },
        value = if (target == PullRequestForgePage.BASE) pr.baseBranch else null,
        onClick = { holder.open(target) },
    )
}

/** One of several choices; a row with its own onClick would show the arrow of a row that opens a page. */
private fun Modifier.choice(label: String, selected: Boolean, enabled: Boolean, onSelect: () -> Unit): Modifier =
    selectable(selected = selected, enabled = enabled, role = Role.RadioButton, onClick = onSelect)
        .semantics { contentDescription = label }

private fun otherBases(state: PullRequestForgeUiState, pr: PullRequestDetail): List<String> =
    state.baseBranches.filter { it != pr.baseBranch && it != pr.headBranch }.distinct()

private fun LazyListScope.baseRows(state: PullRequestForgeUiState, pr: PullRequestDetail, locale: Locale, holder: PullRequestForgeStateHolder) {
    item(key = "current-base") {
        PullRequestCardRow(
            title = pr.baseBranch,
            icon = Icons.Rounded.Check,
            value = PullRequestForgeStrings.current(locale),
        )
    }
    items(otherBases(state, pr), key = { "base:$it" }) { branch ->
        PullRequestCardRow(
            title = branch,
            icon = Icons.AutoMirrored.Rounded.CallSplit,
            modifier = Modifier.choice(branch, selected = false, enabled = !state.isSaving) { holder.requestBase(branch) },
        )
    }
}

private fun LazyListScope.assigneeRows(state: PullRequestForgeUiState, locale: Locale, holder: PullRequestForgeStateHolder) =
    items(state.assignees, key = { "assignee:${it.id}" }) { person ->
        PullRequestCardRow(
            title = person.login,
            icon = if (person.isAssigned) Icons.Rounded.Check else Icons.Rounded.Person,
            detail = person.name,
            value = if (person.isAssigned) PullRequestForgeStrings.assigned(locale) else null,
            modifier = Modifier
                .toggleable(person.isAssigned, enabled = !state.isSaving, role = Role.Checkbox) { holder.toggleAssignee(person) }
                .semantics { contentDescription = person.login },
        )
    }

private fun LazyListScope.milestoneRows(state: PullRequestForgeUiState, locale: Locale, holder: PullRequestForgeStateHolder) {
    // A search or a partial list can leave the current milestone out.
    val noneSet = state.query.isBlank() && !state.isTruncated && state.milestones.none { it.isCurrent }
    if (state.milestones.isNotEmpty()) {
        item(key = "no-milestone") {
            PullRequestCardRow(
                title = PullRequestForgeStrings.clearMilestone(locale),
                icon = Icons.Rounded.Flag,
                modifier = Modifier.choice(PullRequestForgeStrings.clearMilestone(locale), noneSet, !state.isSaving) { holder.selectMilestone(null) },
            )
        }
    }
    items(state.milestones, key = { "milestone:${it.number}" }) { milestone ->
        PullRequestCardRow(
            title = milestone.title,
            icon = if (milestone.isCurrent) Icons.Rounded.Check else Icons.Rounded.Flag,
            detail = milestone.description,
            value = if (milestone.isCurrent) PullRequestForgeStrings.current(locale) else milestone.dueOn?.substringBefore('T'),
            modifier = Modifier.choice(milestone.title, milestone.isCurrent, !state.isSaving) { holder.selectMilestone(milestone.number) },
        )
    }
}

private fun LazyListScope.checkRows(pr: PullRequestDetail, holder: PullRequestForgeStateHolder) =
    items(pr.checks.filter { !it.url.isNullOrBlank() }.sortedBy { PullRequestChecksLogic.sortPriority(it.status) }) { check ->
        val label = PullRequestStatus.check(check)
        PullRequestCardRow(
            title = check.name,
            icon = statusGlyphIcon(label.glyph),
            iconTint = statusToneColor(label.tone),
            value = label.label,
            onClick = { holder.openCheckLog(check) },
        )
    }

private fun LazyListScope.checkLogRows(state: PullRequestForgeUiState, locale: Locale, onOpenUrl: (String) -> Unit) {
    state.check?.url?.let { url ->
        item(key = "open-check") {
            PullRequestCardRow(
                title = PullRequestForgeStrings.openOnProvider(locale),
                icon = Icons.AutoMirrored.Rounded.OpenInNew,
                onClick = { onOpenUrl(url) },
            )
        }
    }
    state.checkLog?.detail?.let { detail ->
        item(key = "log-detail") { QuietLine(detail) }
    }
    val lines = state.checkLog?.log?.lines().orEmpty()
    // Chunks keep a long log scrolling without laying out all of it at once.
    items(lines.chunked(LOG_CHUNK_LINES)) { chunk ->
        GoatSelectionContainer {
            Text(
                text = remember(chunk) { chunk.joinToString("\n") },
                style = GoatTokens.MonoStyle,
                color = GoatTheme.colors.foreground,
                softWrap = false,
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            )
        }
    }
}

private fun LazyListScope.statusRow(state: PullRequestForgeUiState, page: PullRequestForgePage, pr: PullRequestDetail, locale: Locale) {
    val isEmpty = when (page) {
        PullRequestForgePage.BASE -> otherBases(state, pr).isEmpty()
        PullRequestForgePage.ASSIGNEES -> state.assignees.isEmpty()
        PullRequestForgePage.MILESTONE -> state.milestones.isEmpty()
        PullRequestForgePage.DEPLOYMENTS -> state.deployments.let { it == null || it.deployments.isEmpty() && it.pending.isEmpty() }
        PullRequestForgePage.WORKFLOWS -> state.runs.isEmpty()
        PullRequestForgePage.WORKFLOW_RUN -> state.jobs.isEmpty()
        PullRequestForgePage.DISPATCH -> state.workflows.isEmpty()
        PullRequestForgePage.CHECK_LOG -> state.checkLog.let { it?.log == null && it?.detail == null }
        PullRequestForgePage.HOME, PullRequestForgePage.CHECKS, PullRequestForgePage.DISPATCH_FORM -> false
    }
    when {
        state.isLoading && isEmpty || state.isSaving -> item(key = "progress") {
            Box(Modifier.fillMaxWidth().padding(vertical = 20.dp), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(color = GoatTheme.colors.foreground, strokeWidth = 2.dp, modifier = Modifier.size(20.dp))
            }
        }
        isEmpty && state.error == null -> item(key = "empty") { QuietLine(PullRequestForgeStrings.empty(page, locale)) }
        state.isTruncated -> item(key = "truncated") {
            val searches = page == PullRequestForgePage.ASSIGNEES || page == PullRequestForgePage.MILESTONE
            QuietLine(if (searches) PullRequestForgeStrings.truncated(locale) else PullRequestForgeStrings.partial(locale))
        }
    }
}

@Composable
internal fun QuietLine(text: String) = Column(
    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
    verticalArrangement = Arrangement.Center,
) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
}

@Composable
internal fun forgeLocale(): Locale {
    val locales = LocalConfiguration.current.locales
    return if (locales.isEmpty) Locale.getDefault() else locales[0]
}

private const val LOG_CHUNK_LINES = 60
