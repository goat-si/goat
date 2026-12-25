package si.goat.mobile.features.threads.newtask

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.CreateNewFolder
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.cardAlt
import si.goat.mobile.designsystem.theme.iconMuted
import si.goat.mobile.features.liveview.LiveViewHostRpc

private const val SheetHeightFraction = 0.94f
private val ProgressHeight = 2.dp
private val RowMinHeight = 52.dp

/** The folders of [machine] over its own connection, or null when this phone reaches it only through another computer. */
internal fun folderHostOf(coreClient: GoatCoreClient, machine: NewTaskEnvironment): FolderHost? {
    if (machine.fleet != null) return null
    val rpc = coreClient as? LiveViewHostRpc ?: return null
    return object : FolderHost {
        override suspend fun browse(partialPath: String) = browseHostDirectory(rpc, machine.environmentId, partialPath)
        override suspend fun create(parent: String, name: String) = createHostDirectory(rpc, machine.environmentId, parent, name)
    }
}

/** Choose a folder of [machine] to start in. It opens in the home folder, and [onChosen] gets a full path. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun NewTaskFolderBrowserSheet(
    coreClient: GoatCoreClient,
    machine: NewTaskEnvironment,
    onDismiss: () -> Unit,
    onChosen: (String) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val isRelayed = machine.fleet != null
    // The place in the folders outlives a rotation. The list is read again.
    var folder by rememberSaveable(machine.environmentId) { mutableStateOf("") }
    var home by rememberSaveable(machine.environmentId) { mutableStateOf("") }
    var query by rememberSaveable(machine.environmentId) { mutableStateOf("") }
    val browser = remember(coreClient, machine.environmentId, isRelayed) {
        NewTaskFolderBrowser(folderHostOf(coreClient, machine), scope, start = folder.ifEmpty { NO_PROJECT_ROOT }, home = home, query = query)
    }
    val state by browser.state.collectAsStateWithLifecycle()
    LaunchedEffect(browser) {
        browser.load()
        browser.state.collect {
            folder = it.folder.ifEmpty { folder }
            home = it.home
            query = it.query
        }
    }
    GoatModalSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        NewTaskFolderBrowserContent(
            state = state,
            machine = machine.label,
            onSearch = browser::search,
            onSubmit = browser::submit,
            onOpen = browser::open,
            onRetry = browser::retry,
            onCreate = browser::createFolder,
            onStart = { browser.choose(onChosen) },
            onClose = onDismiss,
            modifier = Modifier.fillMaxHeight(SheetHeightFraction),
        )
    }
}

@Composable
internal fun NewTaskFolderBrowserContent(
    state: FolderBrowserState,
    machine: String,
    onSearch: (String) -> Unit,
    onSubmit: () -> Unit,
    onOpen: (String) -> Unit,
    onRetry: () -> Unit,
    onCreate: (String) -> Unit,
    onStart: () -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var naming by rememberSaveable { mutableStateOf(false) }
    Column(modifier.fillMaxWidth().testTag("folder-browser")) {
        GoatSheetHeader(
            title = stringResource(R.string.b33_l7_folder_title, machine),
            onClose = onClose,
            closeContentDescription = tr("Close"),
        )
        GoatSearchField(
            query = state.query,
            placeholder = stringResource(if (state.canBrowse) R.string.b33_l7_folder_search else R.string.b33_l7_folder_path),
            onQueryChange = onSearch,
            onSubmit = onSubmit,
            modifier = Modifier.padding(horizontal = GoatLayout.ScreenHorizontalPadding, vertical = 4.dp),
        )
        if (state.canBrowse) {
            CrumbBar(state, onOpen = onOpen, onNewFolder = { naming = true })
            // The line keeps its place, so nothing moves while a folder loads.
            Box(Modifier.fillMaxWidth().height(ProgressHeight)) {
                if (state.isBusy || state.isSearching) {
                    LinearProgressIndicator(Modifier.fillMaxSize(), color = colors.foregroundMuted, trackColor = Color.Transparent)
                }
            }
        }
        state.problem?.let { ProblemLine(it, machine, onRetry.takeIf { _ -> it.kind == FolderProblemKind.NO_ANSWER && !state.isPathQuery }) }
        Box(
            Modifier
                .padding(horizontal = GoatLayout.ScreenHorizontalPadding, vertical = 8.dp)
                .fillMaxWidth()
                .weight(1f)
                .clip(RoundedCornerShape(NewTaskCardRadius))
                .background(colors.cardAlt),
        ) {
            if (state.canBrowse) FolderList(state, onOpen)
            else Column(Modifier.verticalScroll(rememberScrollState())) { Hint(stringResource(R.string.b33_l7_folder_not_listed, machine)) }
        }
        GoatPrimaryButton(
            text = if (state.target.isEmpty()) tr("Start here") else stringResource(R.string.b33_l7_folder_start, folderName(state.target)),
            onClick = onStart,
            enabled = state.canStart,
            fullWidth = true,
            modifier = Modifier.padding(horizontal = GoatLayout.ScreenHorizontalPadding).padding(bottom = 12.dp),
        )
    }
    if (naming) {
        NewTaskPromptDialog(
            title = stringResource(R.string.b33_l7_folder_new),
            message = stringResource(R.string.b33_l7_folder_new_message, folderLabel(state.folder, state.home)),
            placeholder = stringResource(R.string.b33_l7_folder_name),
            confirmLabel = tr("Create"),
            onConfirm = onCreate,
            onDismiss = { naming = false },
        )
    }
}

@Composable
private fun CrumbBar(state: FolderBrowserState, onOpen: (String) -> Unit, onNewFolder: () -> Unit) {
    val colors = GoatTheme.colors
    val crumbs = state.crumbs
    val scroll = rememberScrollState()
    val homeName = stringResource(R.string.b33_l7_folder_home)
    // The open folder is the last one, and the one to see.
    LaunchedEffect(state.folder, scroll.maxValue) { scroll.scrollTo(scroll.maxValue) }
    Row(
        modifier = Modifier.fillMaxWidth().heightIn(min = GoatLayout.MinTouchTarget).padding(start = 8.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(Modifier.weight(1f).horizontalScroll(scroll), verticalAlignment = Alignment.CenterVertically) {
            crumbs.forEachIndexed { index, crumb ->
                if (index > 0) Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, tint = colors.iconMuted, modifier = Modifier.size(14.dp))
                val isOpen = index == crumbs.lastIndex
                Box(
                    modifier = Modifier
                        .heightIn(min = GoatLayout.MinTouchTarget)
                        .clip(RoundedCornerShape(8.dp))
                        .clickable(enabled = !isOpen, role = Role.Button) { onOpen(crumb.path) }
                        .padding(horizontal = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = crumb.label,
                        style = GoatType.Caption.copy(fontWeight = if (isOpen) FontWeight.SemiBold else FontWeight.Normal),
                        color = if (isOpen) colors.foreground else colors.foregroundMuted,
                        maxLines = 1,
                        modifier = if (crumb.path == state.home) Modifier.semantics { contentDescription = homeName } else Modifier,
                    )
                }
            }
        }
        IconButton(onClick = onNewFolder, enabled = state.folder.isNotEmpty() && !state.isBusy) {
            Icon(
                Icons.Outlined.CreateNewFolder,
                contentDescription = stringResource(R.string.b33_l7_folder_new),
                tint = if (state.folder.isNotEmpty()) colors.foreground else colors.iconMuted,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
private fun FolderList(state: FolderBrowserState, onOpen: (String) -> Unit) {
    val rows = state.rows
    val isFiltered = state.query.isNotBlank()
    val parent = state.parent.takeIf { !isFiltered }
    val list = rememberLazyListState()
    LaunchedEffect(state.folder, state.query) { list.scrollToItem(0) }
    val emptyText = when {
        rows.isNotEmpty() || state.problem != null -> null
        state.isPathQuery || (isFiltered && state.isTruncated) ->
            if (state.foundFor == state.query) stringResource(R.string.b33_l7_folder_no_match, state.query.trim()) else null
        state.folder.isEmpty() -> null
        isFiltered -> stringResource(R.string.b33_l7_folder_no_match, state.query.trim())
        else -> stringResource(R.string.b33_l7_folder_empty, folderName(state.folder))
    }
    LazyColumn(state = list, modifier = Modifier.fillMaxSize().testTag("folder-rows")) {
        if (parent != null) {
            item(key = "parent") {
                val above = folderLabel(parent, state.home)
                BrowserRow(
                    name = "..",
                    detail = above,
                    icon = Icons.Rounded.ArrowUpward,
                    label = stringResource(R.string.b33_l7_folder_parent) + ", " + above,
                ) { onOpen(parent) }
            }
        }
        itemsIndexed(rows, key = { _, entry -> "folder:" + entry.fullPath }) { index, entry ->
            if (index > 0 || parent != null) NewTaskRowDivider()
            BrowserRow(
                name = entry.name,
                // A typed path leads to folders of another one than the open one.
                detail = folderAbove(entry.fullPath)?.takeIf { state.isPathQuery }?.let { folderLabel(it, state.home) },
                icon = Icons.Outlined.Folder,
            ) { onOpen(entry.fullPath) }
        }
        if (state.isTruncated && !isFiltered) item(key = "truncated") { Hint(stringResource(R.string.b33_l7_folder_truncated)) }
        if (emptyText != null) item(key = "empty") { Hint(emptyText) }
    }
}

@Composable
private fun BrowserRow(name: String, detail: String?, icon: ImageVector, label: String? = null, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = RowMinHeight)
            .clickable(role = Role.Button, onClick = onClick)
            .then(if (label != null) Modifier.semantics { contentDescription = label } else Modifier)
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(icon, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp))
        Column(Modifier.weight(1f)) {
            Text(name, style = GoatType.Body, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail != null) MiddleEllipsisText(detail, GoatType.Caption, colors.foregroundMuted)
        }
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.iconMuted, modifier = Modifier.size(18.dp))
    }
}

@Composable
private fun Hint(text: String) {
    Text(
        text = text,
        style = GoatType.Caption,
        color = GoatTheme.colors.foregroundMuted,
        textAlign = TextAlign.Center,
        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 24.dp),
    )
}

@Composable
private fun ProblemLine(problem: FolderProblem, machine: String, onRetry: (() -> Unit)?) {
    val colors = GoatTheme.colors
    val text = when (problem.kind) {
        FolderProblemKind.MISSING -> stringResource(R.string.b33_l7_folder_missing, problem.subject, machine)
        FolderProblemKind.UNREADABLE -> stringResource(R.string.b33_l7_folder_unreadable, problem.subject, machine)
        FolderProblemKind.NO_ANSWER -> stringResource(R.string.b33_l7_folder_no_answer, machine)
        FolderProblemKind.NEEDS_FULL_PATH -> stringResource(R.string.b33_l7_folder_full_path)
        FolderProblemKind.BAD_NAME -> stringResource(R.string.b33_l7_folder_bad_name)
        FolderProblemKind.NAME_TAKEN -> stringResource(R.string.b33_l7_folder_name_taken, problem.subject)
        FolderProblemKind.NOT_CREATED -> stringResource(R.string.b33_l7_folder_not_created, problem.subject)
    }
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = GoatLayout.ScreenHorizontalPadding, end = 8.dp, top = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = text,
            style = GoatType.Caption,
            color = colors.danger,
            modifier = Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
        )
        if (onRetry != null) TextButton(onClick = onRetry) { Text(stringResource(R.string.b33_l7_folder_retry), color = colors.foreground) }
    }
}
