package si.goat.mobile.features.liveview.overlay

import si.goat.mobile.core.rpc.ThreadItemIds
import si.goat.mobile.features.threads.detail.ComposerContextDisplay
import android.graphics.BitmapFactory
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.detail.ThreadPendingJumps
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.find.ConversationFindEntry
import si.goat.mobile.features.threads.find.HistorySearchHit
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.devicepreview.threadDevicePreviews
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserCursor
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.threads.board.boardMenuSubtitle
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/** Menu entries in the Thread actions dropdown (RN ThreadHeader.tsx:55-96). */
enum class Wave11FThreadActionId {
    BOARD,
    COPY_THREAD,
    FIND_IN_THREAD,
    OPEN_SIDE_CHAT,
    COMPUTER_USE_HISTORY,
}

data class Wave11FThreadActionItem(
    val id: Wave11FThreadActionId,
    val title: Wave11FText,
    val subtitleParts: List<Wave11FText> = emptyList(),
)

/**
 * Legacy 2-item subset retained for Wave 11F mount tests (`Wave11FThreadSurfacesTest`).
 */
fun wave11fThreadActionItems(boardSummary: Wave11FBoardSummary?): List<Wave11FThreadActionItem> {
    val items = ArrayList<Wave11FThreadActionItem>(2)
    if (boardSummary != null) {
        items.add(
            Wave11FThreadActionItem(
                id = Wave11FThreadActionId.BOARD,
                title = Wave11FText.Res(R.string.w11f_board_title),
                subtitleParts = boardMenuSubtitle(boardSummary.needsYou, boardSummary.active),
            ),
        )
    }
    items.add(
        Wave11FThreadActionItem(
            id = Wave11FThreadActionId.FIND_IN_THREAD,
            title = Wave11FText.Res(R.string.w11f_find_in_thread),
        ),
    )
    return items
}

/**
 * Full RN Thread actions menu items in RN order (`ThreadHeader.tsx:55-96`, Screenshot 8):
 * Board (when available) -> Copy thread -> Find in thread -> Open side chat (when enabled) ->
 * Computer use history (when available).
 */
fun wave11fThreadActionMenuItems(
    boardSummary: Wave11FBoardSummary?,
    includeCopyThread: Boolean = true,
    includeSideChat: Boolean = true,
    includeComputerUseHistory: Boolean = true,
): List<Wave11FThreadActionItem> {
    val items = ArrayList<Wave11FThreadActionItem>(5)
    if (boardSummary != null) {
        items.add(
            Wave11FThreadActionItem(
                id = Wave11FThreadActionId.BOARD,
                title = Wave11FText.Res(R.string.w11f_board_title),
                subtitleParts = boardMenuSubtitle(boardSummary.needsYou, boardSummary.active),
            ),
        )
    }
    if (includeCopyThread) {
        items.add(
            Wave11FThreadActionItem(
                id = Wave11FThreadActionId.COPY_THREAD,
                title = Wave11FText.Res(R.string.w11f_mount_copy_thread),
            ),
        )
    }
    items.add(
        Wave11FThreadActionItem(
            id = Wave11FThreadActionId.FIND_IN_THREAD,
            title = Wave11FText.Res(R.string.w11f_find_in_thread),
        ),
    )
    if (includeSideChat) {
        items.add(
            Wave11FThreadActionItem(
                id = Wave11FThreadActionId.OPEN_SIDE_CHAT,
                title = Wave11FText.Res(R.string.w11f_mount_open_side_chat),
            ),
        )
    }
    if (includeComputerUseHistory) {
        items.add(
            Wave11FThreadActionItem(
                id = Wave11FThreadActionId.COMPUTER_USE_HISTORY,
                title = Wave11FText.Res(R.string.w11f_mount_computer_use_history),
            ),
        )
    }
    return items
}

enum class Wave11FPreviewChipKind {
    DEVICE,
    BROWSER,
}

/** Label backed by RN English-only resources so chips stay free of hardcoded UI strings. */
sealed interface Wave11FPreviewChipLabel {
    data class Single(@StringRes val resId: Int) : Wave11FPreviewChipLabel

    data class Plural(
        @StringRes val prefixResId: Int,
        val count: Int,
        @StringRes val nounResId: Int,
    ) : Wave11FPreviewChipLabel

    fun format(stringById: (Int) -> String): String = when (this) {
        is Single -> stringById(resId)
        is Plural -> "${stringById(prefixResId)} $count ${stringById(nounResId)}"
    }

    @Composable
    fun resolve(): String = when (this) {
        is Single -> stringResource(resId)
        is Plural -> "${stringResource(prefixResId)} $count ${stringResource(nounResId)}"
    }
}

data class Wave11FPreviewChipModel(
    val kind: Wave11FPreviewChipKind,
    val label: Wave11FPreviewChipLabel,
    val route: GoatRoute,
)

/** RN devices/device-preview-button.tsx:15 ("View device" / "View N devices"). */
fun wave11fDevicePreviewLabel(count: Int): Wave11FPreviewChipLabel = if (count == 1) {
    Wave11FPreviewChipLabel.Single(R.string.w11f_mount_view_device)
} else {
    Wave11FPreviewChipLabel.Plural(
        prefixResId = R.string.w11f_mount_view_prefix,
        count = count,
        nounResId = R.string.w11f_mount_devices_word,
    )
}

/** RN browser/browser-preview-button.tsx:15 ("View browser" / "View N browser tabs"). */
fun wave11fBrowserPreviewLabel(count: Int): Wave11FPreviewChipLabel = if (count == 1) {
    Wave11FPreviewChipLabel.Single(R.string.w11f_mount_view_browser)
} else {
    Wave11FPreviewChipLabel.Plural(
        prefixResId = R.string.w11f_mount_view_prefix,
        count = count,
        nounResId = R.string.w11f_mount_browser_tabs_words,
    )
}

/**
 * Preview chips for a thread (RN floating-working-control.tsx:237-241): device chip when this
 * thread has >= 1 device preview and the route can open, browser chip when >= 1 tab and its route
 * can open.
 */
fun wave11fPreviewChips(
    environmentId: String,
    threadId: String,
    devices: List<DevicePreview>?,
    browserTabs: List<Wave11FBrowserTab>,
    canOpenDevicePreview: Boolean,
    canOpenBrowserPreview: Boolean,
): List<Wave11FPreviewChipModel> {
    if (environmentId.isBlank()) return emptyList()
    val ref = GoatThreadRef(environmentId, threadId)
    val chips = ArrayList<Wave11FPreviewChipModel>(2)
    val deviceCount = devices?.let { threadDevicePreviews(it, threadId).size } ?: 0
    if (deviceCount > 0 && canOpenDevicePreview) {
        chips.add(
            Wave11FPreviewChipModel(
                kind = Wave11FPreviewChipKind.DEVICE,
                label = wave11fDevicePreviewLabel(deviceCount),
                route = GoatRoute.ThreadDevicePreview(ref),
            ),
        )
    }
    if (browserTabs.isNotEmpty() && canOpenBrowserPreview) {
        chips.add(
            Wave11FPreviewChipModel(
                kind = Wave11FPreviewChipKind.BROWSER,
                label = wave11fBrowserPreviewLabel(browserTabs.size),
                route = GoatRoute.ThreadBrowserPreview(ref),
            ),
        )
    }
    return chips
}

/** One floating browser card over the feed (RN ThreadBrowserFloat.tsx:60-100,118-140). */
data class Wave11FBrowserFloatCardModel(
    val tabId: String,
    val machine: String?,
    val route: GoatRoute.ThreadBrowserPreview,
)

fun wave11fBrowserFloatCards(
    environmentId: String,
    threadId: String,
    tabs: List<Wave11FBrowserTab>,
    canOpenBrowserPreview: Boolean,
): List<Wave11FBrowserFloatCardModel> {
    if (environmentId.isBlank() || !canOpenBrowserPreview || tabs.isEmpty()) return emptyList()
    val ref = GoatThreadRef(environmentId, threadId)
    return tabs.map { tab ->
        Wave11FBrowserFloatCardModel(
            tabId = tab.tabId,
            machine = tab.machine?.trim()?.ifEmpty { null },
            route = GoatRoute.ThreadBrowserPreview(ref = ref, tabId = tab.tabId),
        )
    }
}

/** RN ThreadBrowserFloat.tsx:121: "in GOAT browser" plus optional " · <machine>". */
fun formatBrowserFloatSubtitle(inGoatBrowserLabel: String, machine: String?): String {
    val trimmed = machine?.trim()?.ifEmpty { null }
    return if (trimmed != null) "$inGoatBrowserLabel · $trimmed" else inGoatBrowserLabel
}

/** RN ThreadBrowserFloat.tsx:31,118: the card is 184 wide and at least 112 tall (picture plus its label row). */
internal const val BROWSER_FLOAT_WIDTH_DP = 184
internal const val BROWSER_FLOAT_PICTURE_HEIGHT_DP = 80

/** RN ThreadBrowserFloat.tsx:112-113: these reasons show a lock instead of the globe. */
internal fun isBrowserFloatMasked(unavailableReason: String?): Boolean =
    unavailableReason == "private" || unavailableReason == "permission_denied"

/** Largest power-of-two downsample that still covers [targetWidthPx]. */
internal fun browserFloatSampleSize(frameWidth: Int, targetWidthPx: Int): Int {
    var sample = 1
    while (targetWidthPx > 0 && frameWidth / (sample * 2) >= targetWidthPx) sample *= 2
    return sample
}

internal fun decodeBrowserFloatPicture(frame: RemoteBrowserFrame.Image, targetWidthPx: Int): ImageBitmap? = runCatching {
    val options = BitmapFactory.Options().apply { inSampleSize = browserFloatSampleSize(frame.width, targetWidthPx) }
    BitmapFactory.decodeByteArray(frame.bytes, 0, frame.bytes.size, options)?.asImageBitmap()
}.getOrNull()

/** Where the agent's cursor sits on the card, in dp from its top left; null when it is below the part of the page shown. */
internal fun browserFloatCursorOffset(cursor: RemoteBrowserCursor?, frameWidth: Int, frameHeight: Int): Pair<Float, Float>? {
    if (cursor == null || frameWidth <= 0 || frameHeight <= 0) return null
    val x = cursor.fx * BROWSER_FLOAT_WIDTH_DP
    val y = cursor.fy * BROWSER_FLOAT_WIDTH_DP * frameHeight / frameWidth
    return if (y > BROWSER_FLOAT_PICTURE_HEIGHT_DP) null else x.toFloat() to y.toFloat()
}

private fun ThreadFeedItem.isSearchableMessage(): Boolean =
    (kind == ThreadMessageKind.USER || kind == ThreadMessageKind.ASSISTANT) && body.isNotEmpty()

/**
 * Chronological find entries for ConversationFindBar (RN conversationFindMatches.ts:98-106).
 * [items] is newest-first for ThreadDetailScreen's `reverseLayout = true` LazyColumn, so reversing
 * yields oldest-first order and puts the newest match at `matches.lastIndex`.
 */
fun wave11fFindEntries(items: List<ThreadFeedItem>): List<ConversationFindEntry> {
    val entries = ArrayList<ConversationFindEntry>()
    for (index in items.lastIndex downTo 0) {
        val item = items[index]
        if (item.isSearchableMessage()) {
            val text = if (item.kind == ThreadMessageKind.USER) ComposerContextDisplay.forCopy(item.body) else item.body
            entries.add(ConversationFindEntry(id = item.id, text = text))
        }
    }
    return entries
}

/**
 * Maps a matched [entryId] back to its index in newest-first [items] for
 * `LazyListState.animateScrollToItem`.
 */
fun wave11fFindScrollIndex(items: List<ThreadFeedItem>, entryId: String): Int =
    items.indexOfFirst { it.isSearchableMessage() && it.id == entryId }

sealed interface Wave11FHistoryHitAction {
    data class JumpInThread(val scrollIndex: Int) : Wave11FHistoryHitAction
    data class OpenThread(val route: GoatRoute.Thread) : Wave11FHistoryHitAction
    data object None : Wave11FHistoryHitAction
}

/**
 * True when [hit] points at the currently open thread, normalizing host-scoped (`env::threadId`)
 * and unscoped thread identifiers against [environmentId] (iOS `ThreadDetailView.swift:525-527`).
 */
fun isSameWave11FHistoryHitThread(
    environmentId: String,
    currentThreadId: String,
    hit: HistorySearchHit,
): Boolean {
    val parsedCurrent = HostScopedThreadId.parse(currentThreadId, environmentId)
    val hitFallbackEnv = hit.environmentId?.takeIf { it.isNotBlank() } ?: environmentId
    val parsedHit = HostScopedThreadId.parse(hit.threadId, hitFallbackEnv)
    if (parsedHit.threadId != parsedCurrent.threadId || parsedCurrent.threadId.isBlank()) return false
    return parsedHit.environmentId.isBlank() ||
        parsedCurrent.environmentId.isBlank() ||
        parsedHit.environmentId == parsedCurrent.environmentId
}

/**
 * Resolves a Search history tap (RN ConversationFind.tsx:85-94, iOS ThreadDetailView.swift:525-545):
 * jumps in this thread when [hit] targets the current thread, or unwraps [HostScopedThreadId] and
 * opens another thread on its true target host when the navigator can draw it.
 */
fun resolveWave11FHistoryHitAction(
    environmentId: String,
    currentThreadId: String,
    items: List<ThreadFeedItem>,
    hit: HistorySearchHit,
    /** Called with a message this screen does not have yet; its thread loads earlier pages and scrolls to it. */
    onFindLater: (rawThreadId: String, messageId: String) -> Unit = ThreadPendingJumps::request,
    canDrawThread: (GoatRoute.Thread) -> Boolean,
): Wave11FHistoryHitAction {
    if (isSameWave11FHistoryHitThread(environmentId, currentThreadId, hit)) {
        val index = hit.messageId?.let { wave11fFindScrollIndex(items, ThreadItemIds.rowOf(HostScopedThreadId.parse(currentThreadId, environmentId).threadId, it)) } ?: -1
        if (index >= 0) return Wave11FHistoryHitAction.JumpInThread(index)
        hit.messageId?.let { onFindLater(HostScopedThreadId.parse(currentThreadId, environmentId).threadId, it) }
        return Wave11FHistoryHitAction.None
    }
    val hitFallbackEnv = hit.environmentId?.takeIf { it.isNotBlank() } ?: environmentId
    val parsedHit = HostScopedThreadId.parse(hit.threadId, hitFallbackEnv)
    val targetEnvironmentId = parsedHit.environmentId.ifBlank { environmentId.trim() }
    val targetThreadId = parsedHit.threadId
    if (targetEnvironmentId.isBlank() || targetThreadId.isBlank()) return Wave11FHistoryHitAction.None
    val route = GoatRoute.Thread(
        GoatThreadTarget.Existing(GoatThreadRef(targetEnvironmentId, targetThreadId)),
    )
    if (!canDrawThread(route)) return Wave11FHistoryHitAction.None
    hit.messageId?.let { onFindLater(targetThreadId, it) }
    return Wave11FHistoryHitAction.OpenThread(route)
}

/**
 * Remembered [VoiceDraftBinding] bridging a thread composer's `draftText`/`onDraftChange` into
 * [si.goat.mobile.features.voice.VoiceInputBar]. Revision increments only when the text
 * actually changes so recompositions never invalidate an active dictation session, while user edits
 * mid-recording still trigger stale-draft protection.
 */
class Wave11FVoiceDraftBinding(
    private val ownerKey: String,
) : VoiceDraftBinding {
    private var currentText: String = ""
    private var currentOnDraftChange: (String) -> Unit = {}
    private var revision: Long = 0L

    fun sync(text: String, onDraftChange: (String) -> Unit) {
        if (text != currentText) {
            currentText = text
            revision += 1L
        }
        currentOnDraftChange = onDraftChange
    }

    override fun capture(): VoiceDraftSnapshot {
        val caret = currentText.length
        return VoiceDraftSnapshot(
            ownerKey = ownerKey,
            text = currentText,
            selectionStart = caret,
            selectionEnd = caret,
            revision = revision,
        )
    }

    override fun commit(text: String, caret: Int) {
        currentText = text
        revision += 1L
        currentOnDraftChange(text)
    }
}

/**
 * [VoiceDraftBinding] over the shell's [si.goat.mobile.features.threads.detail.ThreadDraftStore] (RN composerDraftsAtom,
 * ThreadComposer.tsx:385-398): the draft and its revision outlive the thread screen, so a dictation finished from the
 * edge pill after leaving the thread still commits into the same draft, and returning never resets the revision.
 */
class Wave11FStoreVoiceDraftBinding(
    private val ownerKey: String,
    private val threadId: String,
    private val store: si.goat.mobile.features.threads.detail.ThreadDraftStore,
) : VoiceDraftBinding {
    override fun capture(): VoiceDraftSnapshot {
        val entry = store.get(threadId)
        val caret = entry.draftText.length
        return VoiceDraftSnapshot(
            ownerKey = ownerKey,
            text = entry.draftText,
            selectionStart = caret,
            selectionEnd = caret,
            revision = entry.draftRevision,
        )
    }

    override fun commit(text: String, caret: Int) {
        store.mutate(threadId) { it.copy(draftText = text, draftRevision = it.draftRevision + 1L) }
    }
}

/** Dictation writes the draft the composer shows, which is stored under the machine-scoped thread key. */
internal fun Wave11FThreadSurfaces.storeVoiceDraftBinding(
    store: si.goat.mobile.features.threads.detail.ThreadDraftStore,
): Wave11FStoreVoiceDraftBinding =
    Wave11FStoreVoiceDraftBinding(wave11fDictationOwnerKey(environmentId, threadId), scopedThreadKey, store)

/** RN composerDraftKey scopes the dictation owner by environment and thread. */
fun wave11fDictationOwnerKey(environmentId: String, threadId: String): String = "thread:$environmentId:$threadId"

/**
 * RN useIsFocused for the composer's dictation owner (useVoiceInputController.ts:42-50): a screen in a stack entry is
 * focused only while it is the top entry, so a form sheet over the thread unfocuses it; the home pane (no entry key,
 * where tablets keep the thread) is focused only while nothing is pushed or presented over it. An unfocused owner
 * shows the app-root edge pill.
 */
fun wave11fNavigationFocused(stack: List<si.goat.mobile.navigation.GoatStackEntry>, entryKey: Long?): Boolean =
    if (entryKey == null) stack.isEmpty() else stack.lastOrNull()?.key == entryKey

