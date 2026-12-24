package si.goat.mobile.features.prs.list

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.prs.data.PullRequestChecksFilter
import si.goat.mobile.features.prs.data.PullRequestDraftFilter
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestFilterOptionKind
import si.goat.mobile.features.prs.data.PullRequestInvolvement
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestReviewFilter
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Published filter menu consumed by the Android header filter button
 * (`features/pull-requests/PullRequestFilterMenuContext.tsx:12-17`).
 */
data class PullRequestHeaderFilterMenu(
    val nodes: List<PullRequestMenuNode>,
    val activeCount: Int,
    val customized: Boolean,
    val onSelect: (String) -> Unit,
)

private val STATE_LABELS = linkedMapOf(
    PullRequestListState.OPEN.wire to "Open",
    PullRequestListState.CLOSED.wire to "Closed",
    PullRequestListState.MERGED.wire to "Merged",
    PullRequestListState.ALL.wire to "All states",
)

private val INVOLVEMENT_LABELS = linkedMapOf(
    PullRequestInvolvement.ALL.wire to "All PRs",
    PullRequestInvolvement.REVIEWING.wire to "Your review",
    PullRequestInvolvement.AUTHORED.wire to "By you",
)

private val DRAFT_LABELS = linkedMapOf(
    "all" to "All drafts",
    PullRequestDraftFilter.ONLY.wire to "Drafts only",
    PullRequestDraftFilter.HIDE.wire to "Hide drafts",
)

private val REVIEW_LABELS = linkedMapOf(
    "all" to "All reviews",
    PullRequestReviewFilter.APPROVED.wire to "Approved",
    PullRequestReviewFilter.CHANGES_REQUESTED.wire to "Changes requested",
    PullRequestReviewFilter.REVIEW_REQUIRED.wire to "Review required",
    PullRequestReviewFilter.NONE.wire to "No reviews",
)

private val CHECKS_LABELS = linkedMapOf(
    "all" to "All checks",
    PullRequestChecksFilter.PASSING.wire to "Passing",
    PullRequestChecksFilter.FAILING.wire to "Failing",
)

private val SORT_LABELS = linkedMapOf(
    PullRequestListSort.UPDATED.wire to "Recently updated",
    PullRequestListSort.CREATED.wire to "Newest created",
    PullRequestListSort.OLDEST.wire to "Oldest updated",
)

private fun countActiveFilters(value: PullRequestListControls, selectedLabels: List<String>): Int =
    (if (value.state != PullRequestListState.OPEN) 1 else 0) +
        (if (value.involvement != PullRequestInvolvement.ALL) 1 else 0) +
        (if (value.filters.author != null) 1 else 0) +
        selectedLabels.size +
        (if (value.filters.draft != null) 1 else 0) +
        (if (value.filters.review != null) 1 else 0) +
        (if (value.filters.checks != null) 1 else 0) +
        (if (value.projectId != null) 1 else 0) +
        (if (value.includeUpstream) 1 else 0)

private fun buildMoreFilterNodes(
    value: PullRequestListControls,
    projects: List<PullRequestProjectOption>,
): List<PullRequestMenuNode> {
    val projectChoices = linkedMapOf("" to "All projects").apply {
        projects.forEach { p -> put("${p.environmentId}\u001F${p.id}", p.title) }
    }
    val selectedProjectKey = if (value.projectId != null && value.projectEnvironmentId != null) {
        "${value.projectEnvironmentId}\u001F${value.projectId}"
    } else {
        ""
    }
    val selectedProjectTitle = projects.firstOrNull {
        it.id == value.projectId && it.environmentId == value.projectEnvironmentId
    }?.title
    return listOf(
        PullRequestMenuNode(
            id = "drafts",
            title = value.filters.draft?.let { DRAFT_LABELS[it.wire] } ?: "Drafts",
            subactions = buildChoiceNodes("draft", DRAFT_LABELS, value.filters.draft?.wire ?: "all"),
        ),
        PullRequestMenuNode(
            id = "reviews",
            title = value.filters.review?.let { REVIEW_LABELS[it.wire] } ?: "Reviews",
            subactions = buildChoiceNodes("review", REVIEW_LABELS, value.filters.review?.wire ?: "all"),
        ),
        PullRequestMenuNode(
            id = "checks",
            title = when (value.filters.checks) {
                PullRequestChecksFilter.PASSING -> "Passing checks"
                PullRequestChecksFilter.FAILING -> "Failing checks"
                null -> "Checks"
            },
            subactions = buildChoiceNodes("checks", CHECKS_LABELS, value.filters.checks?.wire ?: "all"),
        ),
        PullRequestMenuNode(
            id = "projects",
            title = selectedProjectTitle ?: "Project",
            isName = selectedProjectTitle != null,
            subactions = buildChoiceNodes("project", projectChoices, selectedProjectKey),
        ),
        PullRequestMenuNode(
            id = encodeAction("upstream", if (value.includeUpstream) "" else "include"),
            title = "Include upstream repos",
            checked = value.includeUpstream,
        ),
        PullRequestMenuNode(
            id = "sort",
            title = SORT_LABELS[value.sort.wire] ?: "Recently updated",
            subactions = buildChoiceNodes("sort", SORT_LABELS, value.sort.wire),
        ),
    )
}

/**
 * Builds the filter menus and Android full-header filter menu matching
 * `apps/mobile/src/features/pull-requests/PullRequestListFilters.tsx:85-335`.
 */
internal fun buildPullRequestHeaderFilterMenu(
    environments: List<PullRequestEnvironment>,
    environmentId: String?,
    value: PullRequestListControls,
    authors: List<String>,
    labels: List<String>,
    labelColors: Map<String, String>,
    projects: List<PullRequestProjectOption>,
    canOpenFilterSearch: Boolean,
    onEnvironmentChange: (String?) -> Unit,
    onChange: (PullRequestListControls) -> Unit,
    onReset: (includeEnvironment: Boolean) -> Unit,
    onSearch: (PullRequestFilterOptionKind) -> Unit,
): PullRequestHeaderFilterMenu {
    val selectedLabels = PullRequestListLogic.distinctIgnoringCase(value.filters.labels?.flatten().orEmpty())
    val activeCount = countActiveFilters(value, selectedLabels)
    val customized = activeCount > 0 || value.sort != PullRequestListSort.UPDATED || environmentId != null
    val resetNode = PullRequestMenuNode(
        id = encodeAction("reset", "environment"),
        title = "Reset filters",
        enabled = customized,
    )
    val allNodes = listOf(
        PullRequestMenuNode("environment", "Environment", subactions = buildEnvironmentNodes(environments, environmentId)),
        PullRequestMenuNode("state", "State", subactions = buildChoiceNodes("state", STATE_LABELS, value.state.wire)),
        PullRequestMenuNode("involvement", "Involvement", subactions = buildChoiceNodes("involvement", INVOLVEMENT_LABELS, value.involvement.wire)),
        PullRequestMenuNode("labels", "Labels", subactions = buildLabelNodes(selectedLabels, labels, labelColors, canOpenFilterSearch)),
        PullRequestMenuNode("author", "Author", subactions = buildAuthorNodes(value.filters.author, authors, canOpenFilterSearch)),
    ) + buildMoreFilterNodes(value, projects) + resetNode

    val onSelect: (String) -> Unit = { raw ->
        handleFilterSelection(
            raw = raw,
            environments = environments,
            projects = projects,
            value = value,
            selectedLabels = selectedLabels,
            onEnvironmentChange = onEnvironmentChange,
            onChange = onChange,
            onReset = onReset,
            onSearch = onSearch,
        )
    }

    return PullRequestHeaderFilterMenu(
        nodes = allNodes,
        activeCount = activeCount,
        customized = customized,
        onSelect = onSelect,
    )
}

/**
 * Horizontal filter chip row matching Android branch of `PullRequestListFilters.tsx:336-420`:
 * Saved views, Environment (when >1), State, Involvement, Labels, Author.
 */
@Composable
fun PullRequestListFiltersBar(
    uiState: PullRequestListUiState,
    sidebar: Boolean,
    canOpenFilterSearch: Boolean,
    onEnvironmentChange: (String?) -> Unit,
    onChange: (PullRequestListControls) -> Unit,
    onReset: (includeEnvironment: Boolean) -> Unit,
    onSearch: (PullRequestFilterOptionKind) -> Unit,
    onApplySavedView: (PullRequestSavedView) -> Unit,
    onRequestSaveView: () -> Unit,
    onRequestRenameView: (PullRequestSavedView) -> Unit,
    onUpdateSavedView: (PullRequestSavedView) -> Unit,
    onDeleteSavedView: (PullRequestSavedView) -> Unit,
    onRequestClearUnreadableViews: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val value = uiState.menuControls
    val selectedLabels = remember(value.filters.labels) {
        PullRequestListLogic.distinctIgnoringCase(value.filters.labels?.flatten().orEmpty())
    }
    val author = value.filters.author

    val onSelectAction: (String) -> Unit = { raw ->
        handleFilterSelection(
            raw = raw,
            environments = uiState.environments,
            projects = uiState.projects,
            value = value,
            selectedLabels = selectedLabels,
            onEnvironmentChange = onEnvironmentChange,
            onChange = onChange,
            onReset = onReset,
            onSearch = onSearch,
        )
    }

    val activeCount = countActiveFilters(value, selectedLabels)
    val customized = activeCount > 0 || value.sort != PullRequestListSort.UPDATED
    val moreFilterNodes = buildMoreFilterNodes(value, uiState.projects) + PullRequestMenuNode(
        id = encodeAction("reset", ""),
        title = tr("Reset filters"),
        enabled = customized,
    )

    Row(
        modifier = modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(
                start = if (sidebar) 20.dp else 16.dp,
                end = if (sidebar) 20.dp else 16.dp,
                top = 4.dp,
                bottom = 8.dp,
            ),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        PullRequestSavedViewsChip(
            uiState = uiState,
            onApplyView = onApplySavedView,
            onRequestSave = onRequestSaveView,
            onRequestRename = onRequestRenameView,
            onUpdateView = onUpdateSavedView,
            onDeleteView = onDeleteSavedView,
            onRequestClearUnreadable = onRequestClearUnreadableViews,
        )

        FilterMenuChip(
            label = if (activeCount > 0) activeCount.toString() else tr("Filters"),
            selected = activeCount > 0,
            accessibilityLabel = if (activeCount > 0) tr("Filters, $activeCount active") else tr("More filters"),
            nodes = moreFilterNodes,
            leadingIcon = Icons.Rounded.FilterList,
            trailingChevron = false,
            onSelect = onSelectAction,
        )

        if (uiState.environments.size > 1) {
            val envLabel = uiState.environments
                .firstOrNull { it.id == uiState.selectedEnvironmentId }?.name
                ?: stringResource(R.string.settings_suite_scope_all_envs)
            FilterMenuChip(
                label = envLabel,
                selected = false,
                accessibilityLabel = tr("Choose pull request environment"),
                nodes = buildEnvironmentNodes(uiState.environments, uiState.selectedEnvironmentId),
                onSelect = onSelectAction,
            )
        }

        FilterMenuChip(
            label = when (value.state) {
                PullRequestListState.OPEN -> stringResource(R.string.pr_status_open)
                PullRequestListState.MERGED -> stringResource(R.string.pr_status_merged)
                PullRequestListState.CLOSED -> stringResource(R.string.pr_status_closed)
                else -> tr(STATE_LABELS.getValue(value.state.wire))
            },
            selected = value.state != PullRequestListState.OPEN,
            accessibilityLabel = tr("Filter by state"),
            nodes = buildChoiceNodes("state", STATE_LABELS, value.state.wire),
            onSelect = onSelectAction,
        )

        FilterMenuChip(
            label = tr(INVOLVEMENT_LABELS.getValue(value.involvement.wire)),
            selected = value.involvement != PullRequestInvolvement.ALL,
            accessibilityLabel = tr("Filter by involvement"),
            nodes = buildChoiceNodes("involvement", INVOLVEMENT_LABELS, value.involvement.wire),
            onSelect = onSelectAction,
        )

        FilterMenuChip(
            label = if (selectedLabels.isNotEmpty()) tr("Labels ${selectedLabels.size}") else tr("Labels"),
            selected = selectedLabels.isNotEmpty(),
            accessibilityLabel = tr("Filter by label"),
            nodes = buildLabelNodes(selectedLabels, uiState.knownLabels, uiState.labelColors, canOpenFilterSearch),
            onSelect = onSelectAction,
        )

        FilterMenuChip(
            label = when (author) {
                "me" -> tr("By you")
                null -> tr("Author")
                else -> author
            },
            selected = author != null,
            accessibilityLabel = tr("Filter by author"),
            nodes = buildAuthorNodes(author, uiState.knownAuthors, canOpenFilterSearch),
            onSelect = onSelectAction,
        )
    }
}

@Composable
private fun FilterMenuChip(
    label: String,
    selected: Boolean,
    accessibilityLabel: String,
    nodes: List<PullRequestMenuNode>,
    onSelect: (String) -> Unit,
    leadingIcon: ImageVector? = null,
    trailingChevron: Boolean = true,
) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        PullRequestFilterChip(
            label = label,
            selected = selected,
            accessibilityLabel = accessibilityLabel,
            leadingIcon = leadingIcon,
            trailingChevron = trailingChevron,
            onClick = { expanded = true },
        )
        PullRequestNestedMenu(
            expanded = expanded,
            title = accessibilityLabel,
            nodes = nodes,
            onDismiss = { expanded = false },
            onSelect = onSelect,
        )
    }
}

private fun encodeAction(field: String, value: String): String = "$field\u001E$value"

private fun buildChoiceNodes(
    field: String,
    options: Map<String, String>,
    selected: String,
): List<PullRequestMenuNode> = options.map { (value, title) ->
    PullRequestMenuNode(
        id = encodeAction(field, value),
        title = title,
        checked = value == selected,
        isName = value.isNotEmpty() && (field == "environment" || field == "project" || field == "author" && value != "me"),
    )
}

private fun buildEnvironmentNodes(
    environments: List<PullRequestEnvironment>,
    environmentId: String?,
): List<PullRequestMenuNode> {
    val options = linkedMapOf("" to "All environments").apply {
        environments.forEach { put(it.id, it.name) }
    }
    return buildChoiceNodes("environment", options, environmentId.orEmpty())
}

private fun buildLabelNodes(
    selectedLabels: List<String>,
    knownLabels: List<String>,
    labelColors: Map<String, String>,
    canOpenFilterSearch: Boolean,
): List<PullRequestMenuNode> {
    val combined = PullRequestListLogic.distinctIgnoringCase(selectedLabels + knownLabels).take(60)
    return buildList {
        if (canOpenFilterSearch) {
            add(PullRequestMenuNode(encodeAction("search", "labels"), "Search labels…", isSearch = true))
        }
        add(PullRequestMenuNode(encodeAction("labels", ""), "All labels", checked = selectedLabels.isEmpty()))
        combined.forEach { label ->
            add(
                PullRequestMenuNode(
                    id = encodeAction("label", label),
                    title = label,
                    checked = PullRequestListLogic.includesIgnoringCase(selectedLabels, label),
                    dotColorHex = labelColors[label.lowercase()],
                    isName = true,
                ),
            )
        }
    }
}

private fun buildAuthorNodes(
    author: String?,
    knownAuthors: List<String>,
    canOpenFilterSearch: Boolean,
): List<PullRequestMenuNode> {
    val combined = PullRequestListLogic.distinctIgnoringCase(
        (if (author != null && author != "me") listOf(author) else emptyList()) + knownAuthors,
    ).take(60)
    val choices = linkedMapOf("" to "All authors", "me" to "Me").apply {
        combined.forEach { put(it, it) }
    }
    return buildList {
        if (canOpenFilterSearch) {
            add(PullRequestMenuNode(encodeAction("search", "authors"), "Search authors…", isSearch = true))
        }
        addAll(buildChoiceNodes("author", choices, author.orEmpty()))
    }
}

private fun handleFilterSelection(
    raw: String,
    environments: List<PullRequestEnvironment>,
    projects: List<PullRequestProjectOption>,
    value: PullRequestListControls,
    selectedLabels: List<String>,
    onEnvironmentChange: (String?) -> Unit,
    onChange: (PullRequestListControls) -> Unit,
    onReset: (includeEnvironment: Boolean) -> Unit,
    onSearch: (PullRequestFilterOptionKind) -> Unit,
) {
    val sep = raw.indexOf('\u001E')
    if (sep < 0) return
    val field = raw.substring(0, sep)
    val next = raw.substring(sep + 1)
    when (field) {
        "environment" -> {
            if (next.isEmpty()) onEnvironmentChange(null)
            else if (environments.any { it.id == next }) onEnvironmentChange(next)
        }
        "reset" -> onReset(next == "environment")
        "state" -> PullRequestListState.entries.firstOrNull { it.wire == next }?.let {
            onChange(value.copy(state = it))
        }
        "involvement" -> PullRequestInvolvement.entries.firstOrNull { it.wire == next }?.let {
            onChange(value.copy(involvement = it))
        }
        "sort" -> PullRequestListSort.fromWire(next)?.let {
            onChange(value.copy(sort = it))
        }
        "upstream" -> onChange(value.copy(includeUpstream = next == "include"))
        "project" -> {
            val match = projects.firstOrNull { "${it.environmentId}\u001F${it.id}" == next }
            onChange(value.copy(projectId = match?.id, projectEnvironmentId = match?.environmentId))
        }
        "label" -> {
            val toggled = PullRequestListLogic.toggledPullRequestLabels(selectedLabels, next)
            onChange(
                value.copy(
                    filters = value.filters.copy(
                        labels = toggled.takeIf { it.isNotEmpty() }?.map { listOf(it) },
                    ),
                ),
            )
        }
        "labels" -> onChange(value.copy(filters = value.filters.copy(labels = null)))
        "author" -> onChange(value.copy(filters = value.filters.copy(author = next.ifEmpty { null })))
        "search" -> when (next) {
            "labels" -> onSearch(PullRequestFilterOptionKind.LABELS)
            "authors" -> onSearch(PullRequestFilterOptionKind.AUTHORS)
        }
        "draft" -> onChange(
            value.copy(
                filters = value.filters.copy(
                    draft = if (next == "all") null else PullRequestDraftFilter.entries.firstOrNull { it.wire == next },
                ),
            ),
        )
        "review" -> onChange(
            value.copy(
                filters = value.filters.copy(
                    review = if (next == "all") null else PullRequestReviewFilter.entries.firstOrNull { it.wire == next },
                ),
            ),
        )
        "checks" -> onChange(
            value.copy(
                filters = value.filters.copy(
                    checks = if (next == "all") null else PullRequestChecksFilter.entries.firstOrNull { it.wire == next },
                ),
            ),
        )
    }
}
