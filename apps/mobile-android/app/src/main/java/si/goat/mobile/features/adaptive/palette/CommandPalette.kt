package si.goat.mobile.features.adaptive.palette

import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.components.GoatSearchClearButton
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.rememberBoundedClipboard
import si.goat.mobile.designsystem.components.requestFocusWhenShown
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.notes.rememberNotesComputers
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.adaptive.deriveOverlaySpan
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.THREAD_JUMP_COMMANDS
import si.goat.mobile.features.adaptive.keyboard.commandFor
import si.goat.mobile.features.adaptive.keyboard.threadJumpIndex
import si.goat.mobile.features.adaptive.keyboard.toHardwareKeyChord
import si.goat.mobile.features.adaptive.rememberWindowFold
import si.goat.mobile.features.adaptive.separatingFold
import si.goat.mobile.features.adaptive.FoldAxis
import si.goat.mobile.designsystem.theme.GoatTheme

/** The keys the open palette takes (CommandPalette.tsx:93-99). */
private val PALETTE_COMMANDS: Set<HardwareKeyboardCommand> = setOf(
    HardwareKeyboardCommand.CommandPalette,
    HardwareKeyboardCommand.PaletteDismiss,
    HardwareKeyboardCommand.PaletteNext,
    HardwareKeyboardCommand.PalettePrevious,
) + THREAD_JUMP_COMMANDS

/**
 * RN CommandPalette (features/keyboard/CommandPalette.tsx:180-826), opened by Ctrl+K: a search field over
 * commands, projects and threads, message matches from the paired machines under "In messages", arrow keys and
 * Ctrl+1..9 to pick, Escape or Ctrl+K or the backdrop to close. On a separating vertical fold the card keeps to
 * one side of it (commandPaletteSideInsets, lib/adaptive-viewport.ts:652-664). A picked row runs after the
 * palette closes.
 */
@Composable
fun CommandPalette(
    navigator: GoatNavigator,
    coreClient: GoatCoreClient,
    onNewTask: (() -> Unit)?,
    /** The Ctrl+Shift+C action, for "Copy PR link or thread"; null leaves the row out. */
    onCopyThreadReference: ((GoatThreadRef) -> Unit)?,
    onClose: () -> Unit,
) {
    val snapshot by coreClient.workspace.collectAsStateWithLifecycle()
    val clipboard = rememberBoundedClipboard()
    val labels = paletteLabels()
    var projects by remember { mutableStateOf<List<PaletteProject>>(emptyList()) }
    LaunchedEffect(coreClient) {
        projects = (coreClient.loadPaletteProjects() as? CoreValueResult.Success)?.value.orEmpty()
    }
    // RN Goat2HostMemoryProbe: one probe per paired machine, collected into the machines that serve memory.
    val hostIds = snapshot.hosts.map { it.id }
    var memoryHosts by remember { mutableStateOf<Set<String>>(emptySet()) }
    LaunchedEffect(coreClient, hostIds) {
        memoryHosts = hostIds.filterTo(HashSet()) { id ->
            (coreClient.hostMemoryAvailable(id) as? CoreValueResult.Success)?.value == true
        }
    }
    val now = remember { System.currentTimeMillis() }
    var query by remember { mutableStateOf("") }
    var selection by remember { mutableStateOf<String?>(null) }
    val activeThread = navigator.stack.lastOrNull()?.route?.threadRef
    val environmentLabels = snapshot.hosts.associate { it.id to it.name }
    val items = buildCommandPaletteItems(
        navigator = navigator,
        labels = labels,
        sources = PaletteSources(snapshot.threads, projects, activeThread, environmentLabels),
        onNewTask = onNewTask,
        copyText = { clipboard.copy(it) },
        onCopyThreadReference = onCopyThreadReference,
        // RN memoryPaletteAvailable: the open thread's machine, or any machine when no thread is open.
        memoryAvailable = activeThread?.let { it.environmentId in memoryHosts } ?: memoryHosts.isNotEmpty(),
        notesAvailable = rememberNotesComputers(coreClient)?.isNotEmpty() == true,
    )
    val search = rememberPaletteMessageSearch(coreClient, snapshot.hosts.filter { it.isOnline }.map { it.id }, query)
    var shownOrder by remember { mutableStateOf<ShownOrder?>(null) }
    val ranked = rankPaletteMessageKeys(items, search.matches, query, now)
    val order = nextShownOrder(shownOrder, search.query, ranked, PALETTE_MESSAGE_LIMIT)
    if (order !== shownOrder) shownOrder = order
    val messageKeys = order.keys.take(order.shown)
    val activeKey = activeThread?.let { threadSearchMatchKey(it.environmentId, it.threadId) }
    val results = filterCommandPaletteItems(items, query, messageKeys, now).let { ranked ->
        if (query.isNotBlank()) ranked else ranked.filter { it.item.key != activeKey }
    }
    val selectedIndex = results.indexOfFirst { it.item.key == selection }.coerceAtLeast(0)
    val firstMessageIndex = results.indexOfFirst { it.fromMessages }
    val snippets = search.matches.associateBy({ threadSearchMatchKey(it.environmentId, it.threadId) }, { it.snippet })

    fun run(result: CommandPaletteResult) {
        onClose()
        val item = result.item
        if (item.kind == CommandPaletteItemKind.THREAD && query.isNotBlank() && !query.startsWith(">") && !item.secondary) {
            snapshot.threads.firstOrNull { threadSearchMatchKey(it.environmentId, it.id) == item.key }
                ?.let { claimThreadOpen(it.environmentId, it.id, System.currentTimeMillis()) }
        }
        item.run()
    }

    fun onPaletteCommand(command: HardwareKeyboardCommand) {
        when (command) {
            HardwareKeyboardCommand.CommandPalette, HardwareKeyboardCommand.PaletteDismiss -> onClose()
            HardwareKeyboardCommand.PaletteNext, HardwareKeyboardCommand.PalettePrevious -> {
                val direction = if (command == HardwareKeyboardCommand.PaletteNext) 1 else -1
                selection = results.getOrNull(nextPaletteIndex(selectedIndex, direction, results.size))?.item?.key
            }
            else -> results.getOrNull(threadJumpIndex(command))?.let(::run)
        }
    }

    val fold by rememberWindowFold()
    Dialog(onDismissRequest = onClose, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        val closeLabel = stringResource(R.string.palette_close)
        BoxWithConstraints(
            Modifier
                .fillMaxSize()
                .onPreviewKeyEvent { event ->
                    val command = commandFor(event.toHardwareKeyChord(), PALETTE_COMMANDS) ?: return@onPreviewKeyEvent false
                    onPaletteCommand(command)
                    true
                },
        ) {
            val hinge = separatingFold(fold)?.takeIf { it.axis == FoldAxis.VERTICAL }?.bounds
            val span = deriveOverlaySpan(maxWidth.value, hinge)
            val windowHeight = maxHeight.value
            Box(
                Modifier
                    .fillMaxSize()
                    .background(MaterialTheme.colorScheme.scrim.copy(alpha = BACKDROP_ALPHA))
                    .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null, onClick = onClose)
                    .semantics { contentDescription = closeLabel },
            )
            Box(
                Modifier
                    .offset(x = span.left.dp)
                    .width(span.width.dp)
                    .fillMaxSize()
                    .windowInsetsPadding(WindowInsets.safeDrawing)
                    .imePadding()
                    .padding(horizontal = 16.dp, vertical = 16.dp),
                contentAlignment = Alignment.Center,
            ) {
                PaletteCard(
                    query = query,
                    onQueryChange = {
                        query = it
                        selection = null
                    },
                    results = results,
                    selectedIndex = selectedIndex,
                    firstMessageIndex = firstMessageIndex,
                    snippets = snippets,
                    pending = search.pending,
                    failed = search.failed,
                    maxCardHeight = (windowHeight - 80f).coerceAtLeast(0f),
                    onRun = ::run,
                    onClose = onClose,
                )
            }
        }
    }
}

@Composable
private fun PaletteCard(
    query: String,
    onQueryChange: (String) -> Unit,
    results: List<CommandPaletteResult>,
    selectedIndex: Int,
    firstMessageIndex: Int,
    snippets: Map<String, String>,
    pending: Boolean,
    failed: Boolean,
    maxCardHeight: Float,
    onRun: (CommandPaletteResult) -> Unit,
    onClose: () -> Unit,
) {
    val colors = GoatTheme.colors
    val focus = remember { FocusRequester() }
    val listState = rememberLazyListState()
    LaunchedEffect(Unit) { focus.requestFocusWhenShown() }
    LaunchedEffect(selectedIndex, results.size) {
        if (results.isNotEmpty()) listState.scrollToItem(selectedIndex.coerceIn(0, results.lastIndex))
    }
    val searchLabel = stringResource(R.string.palette_search_label)
    var focused by remember { mutableStateOf(false) }
    Column(
        Modifier
            .widthIn(max = CARD_MAX_WIDTH.dp)
            .fillMaxWidth()
            .height(minOf(CARD_MAX_HEIGHT, maxCardHeight).dp)
            .background(colors.card, RoundedCornerShape(20.dp))
            .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) {},
    ) {
        Row(
            Modifier.padding(start = 23.dp, end = 8.dp, top = 9.dp, bottom = 5.dp).height(GoatTokens.MinTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            androidx.compose.material3.Icon(Icons.Outlined.Search, contentDescription = null, modifier = Modifier.size(15.dp), tint = colors.foregroundMuted)
            Box(Modifier.weight(1f)) {
                if (query.isEmpty()) {
                    Text(stringResource(R.string.palette_search_placeholder), style = MaterialTheme.typography.bodyLarge, color = colors.foregroundTertiary, maxLines = 1)
                }
                BasicTextField(
                    value = query,
                    onValueChange = onQueryChange,
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                    cursorBrush = SolidColor(colors.focus),
                    keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Go),
                    keyboardActions = KeyboardActions(onGo = { results.getOrNull(selectedIndex)?.let(onRun) }),
                    modifier = Modifier.fillMaxWidth().focusRequester(focus).onFocusChanged { focused = it.isFocused }.semantics { contentDescription = searchLabel },
                )
            }
            GoatSearchClearButton(query, focused, onClear = { onQueryChange("") }, onExit = onClose)
        }
        LazyColumn(state = listState, modifier = Modifier.weight(1f).fillMaxWidth()) {
            if (results.isEmpty()) {
                item {
                    Text(
                        text = stringResource(
                            when {
                                pending -> R.string.palette_searching
                                failed -> R.string.palette_search_failed
                                else -> R.string.palette_no_results
                            },
                        ),
                        color = colors.foregroundMuted,
                        style = MaterialTheme.typography.bodyLarge,
                        modifier = Modifier.fillMaxWidth().padding(20.dp),
                    )
                }
            }
            itemsIndexed(results, key = { _, result -> result.item.key }) { index, result ->
                if (index == firstMessageIndex) {
                    Text(
                        stringResource(R.string.palette_in_messages),
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(start = 20.dp, top = 8.dp).height(18.dp),
                    )
                }
                PaletteRow(
                    result = result,
                    selected = index == selectedIndex,
                    snippet = if (result.fromMessages) snippets[result.item.key] else null,
                    onClick = { onRun(result) },
                )
            }
            if (results.isNotEmpty() && !query.startsWith(">") && (pending || failed)) {
                item {
                    Text(
                        stringResource(if (pending) R.string.palette_searching_messages else R.string.palette_search_failed),
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(start = 20.dp, top = 8.dp, bottom = 8.dp),
                    )
                }
            }
        }
    }
}

private const val CARD_MAX_HEIGHT = 520f
private const val CARD_MAX_WIDTH = 600f
private const val BACKDROP_ALPHA = 0.32f
