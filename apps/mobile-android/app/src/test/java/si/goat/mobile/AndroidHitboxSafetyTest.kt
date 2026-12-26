package si.goat.mobile

import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.BOT_CHAT_DOCKS_TAG
import si.goat.mobile.features.bots.chat.BOT_CHAT_TOP_BANNERS_TAG
import si.goat.mobile.features.bots.chat.GoatBotChatDocksColumn
import si.goat.mobile.features.bots.chat.GoatBotChatTopBanners
import si.goat.mobile.features.liveview.overlay.BrowserFloatHiddenCards
import si.goat.mobile.features.media.studio.MEDIA_MASK_CANVAS_TAG
import si.goat.mobile.features.media.studio.MediaMaskCanvasOverlay
import si.goat.mobile.features.media.studio.MediaMaskCanvasState
import si.goat.mobile.features.media.studio.MediaMaskStrings
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ComposerCopy
import si.goat.mobile.features.threads.detail.ThreadQueueStrip
import si.goat.mobile.features.threads.detail.ThreadUserMessageFooter
import si.goat.mobile.features.threads.detail.ThreadUserMessageRow
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2PendingRow
import si.goat.mobile.features.threads.list.ThreadRowAction
import si.goat.mobile.features.threads.list.ThreadRowActionIcon
import si.goat.mobile.features.threads.list.ThreadRowActionResolver
import si.goat.mobile.features.threads.list.ThreadRowSwipeAction
import si.goat.mobile.features.voice.EDGE_PILL_CANCEL_TAG
import si.goat.mobile.features.voice.EDGE_PILL_COLLAPSE_TAG
import si.goat.mobile.features.voice.EdgeDictationPill
import si.goat.mobile.features.voice.GlobalVoiceInputSnapshot
import si.goat.mobile.features.voice.VoiceInputState
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.live.LIVE_CALL_PILL_END_TAG
import si.goat.mobile.features.voice.live.LIVE_CALL_PILL_MUTE_TAG
import si.goat.mobile.features.voice.live.LiveCallPill
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Android UX audit P0/P1: destructive controls ask first or can be undone, sit apart from their neighbours, and the bot
 * chat's docks share one height so the transcript is never squeezed away.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], application = android.app.Application::class, qualifiers = "w411dp-h891dp-mdpi")
class AndroidHitboxSafetyTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private fun string(id: Int) = context.getString(id)

    private fun show(content: @androidx.compose.runtime.Composable () -> Unit, check: Beta22TestScreen.() -> Unit) {
        val screen = Beta22TestScreen {
            GoatNativeTheme(darkTheme = false) {
                CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) { content() }
            }
        }
        try {
            screen.settle()
            screen.check()
        } finally {
            screen.close()
        }
    }

    // ---- Browser preview: hiding is local ----

    @Test
    fun aHiddenBrowserCardStaysHiddenOnlyForItsOwnThreadAndTab() {
        BrowserFloatHiddenCards.resetForTest()
        try {
            BrowserFloatHiddenCards.hide("env::t1", "one")
            val keys = BrowserFloatHiddenCards.keys.value
            assertTrue(BrowserFloatHiddenCards.isHidden(keys, "env::t1", "one"))
            assertFalse("another tab of the thread still shows", BrowserFloatHiddenCards.isHidden(keys, "env::t1", "two"))
            assertFalse("the same tab id in another thread still shows", BrowserFloatHiddenCards.isHidden(keys, "env::t2", "one"))
        } finally {
            BrowserFloatHiddenCards.resetForTest()
        }
    }

    // ---- Queue delete asks first ----

    private val queued = listOf(
        OutboxMessageItem(id = "q1", threadId = "e::t", text = "first", status = OutboxStatus.QUEUED),
        OutboxMessageItem(id = "q2", threadId = "e::t", text = "second", status = OutboxStatus.QUEUED),
    )

    @Test
    fun theQueueStripsCrossAsksBeforeItRemovesAMessage() {
        val removed = mutableListOf<String>()
        show({
            ThreadQueueStrip(
                queuedItems = queued, initialExpanded = true,
                onEdit = { _, _ -> }, onMoveUp = {}, onMoveDown = {}, onPromoteToSteer = {}, onCancel = { removed += it },
            )
        }) {
            click(ComposerCopy.removeQueuedA11y(ko = false))
            assertTrue("one tap removes nothing", removed.isEmpty())
            assertTrue(texts().toString(), has(string(R.string.hb_queue_remove_title)))
            click(string(R.string.action_cancel))
            assertFalse(has(string(R.string.hb_queue_remove_title)))
            assertTrue(removed.isEmpty())
            click(ComposerCopy.removeQueuedA11y(ko = false))
            click(string(R.string.hb_queue_remove))
            assertEquals(listOf("q1"), removed)
        }
    }

    @Test
    fun theQueueStripsCrossStandsApartFromMove() {
        show({
            ThreadQueueStrip(
                queuedItems = queued, initialExpanded = true,
                onEdit = { _, _ -> }, onMoveUp = {}, onMoveDown = {}, onPromoteToSteer = {}, onCancel = {},
            )
        }) {
            val move = touchAreaOf(ComposerCopy.moveDownA11y(ko = false))
            val remove = touchAreaOf(ComposerCopy.removeQueuedA11y(ko = false))
            val gapDp = (remove.left - move.right) / context.resources.displayMetrics.density
            assertTrue("gap ${gapDp}dp", gapDp >= 8f)
        }
    }

    @Test
    fun aQueuedMessageInTheFeedAsksBeforeItIsRemoved() {
        var removed = 0
        val footer = ThreadUserMessageFooter(null, pending = true, onEditPending = {}, onCancelQueued = { removed++ })
        show({ ThreadUserMessageRow(ThreadFeedItem("m1", ThreadMessageKind.USER, "", "hello", "9:41", createdAtEpochMs = 1), footer, onCopy = {}, onOpenThreadLink = {}) }) {
            val edit = touchAreaOf(string(R.string.b23t_edit_message))
            val remove = touchAreaOf(string(R.string.b23t_cancel_queued))
            val gapDp = (remove.left - edit.right) / context.resources.displayMetrics.density
            assertTrue("touch areas ${gapDp}dp apart", gapDp >= 8f)
            click(string(R.string.b23t_cancel_queued))
            assertEquals(0, removed)
            assertTrue(texts().toString(), has(string(R.string.hb_queue_remove_title)))
            click(string(R.string.hb_queue_remove))
            assertEquals(1, removed)
        }
    }

    // ---- Full swipes that lose something ask first ----

    @Test
    fun onlyAFullSwipeThatStopsAThreadAsksFirst() {
        fun swipe(action: ThreadRowAction, destructive: Boolean) = ThreadRowSwipeAction(action, "x", ThreadRowActionIcon.CHECK, destructive, "x")
        assertTrue(ThreadRowActionResolver.fullSwipeNeedsConfirmation(swipe(ThreadRowAction.Stop, destructive = true)))
        assertFalse(ThreadRowActionResolver.fullSwipeNeedsConfirmation(swipe(ThreadRowAction.Settle, destructive = false)))
        assertFalse(ThreadRowActionResolver.fullSwipeNeedsConfirmation(swipe(ThreadRowAction.Archive, destructive = false)))
        assertFalse(ThreadRowActionResolver.fullSwipeNeedsConfirmation(swipe(ThreadRowAction.MarkRead, destructive = false)))
        assertFalse(ThreadRowActionResolver.fullSwipeNeedsConfirmation(swipe(ThreadRowAction.Unsnooze, destructive = false)))
    }

    @Test
    fun aFullSwipeAsksBeforeItDiscardsADraft() {
        var discarded = 0
        val entry = ThreadListV2Entry.PendingRow(PendingThreadDraft("d1", "Plan the trip", "host-1"), showPendingDivider = false, showTrailingDivider = false)
        show({
            Column {
                Box(Modifier.width(411.dp).testTag("pending-row")) {
                    ThreadListV2PendingRow(entry, onSelectDraft = {}, onDiscardDraft = { discarded++ })
                }
            }
        }) {
            dragAcrossTag("pending-row", -380f)
            assertEquals("a fling alone discards nothing", 0, discarded)
            assertTrue(texts().toString(), has(string(R.string.hb_swipe_discard_draft_title)))
            click(string(R.string.hb_swipe_discard))
            assertEquals(1, discarded)
        }
    }

    // ---- Mask: Clear can be undone, and leaving asks ----

    @Test
    fun clearIsOneMoreStepUndoReverses() {
        var state = MediaMaskCanvasState().beginStroke(0.1f, 0.1f).appendPoint(0.2f, 0.2f).finishStroke()
            .beginStroke(0.5f, 0.5f).finishStroke()
        val painted = state.strokes
        state = state.clear()
        assertTrue(state.strokes.isEmpty())
        assertTrue("a cleared mask can be brought back", state.canUndo)
        assertTrue("closing now would lose it", state.hasUnsavedStrokes)
        state = state.beginStroke(0.9f, 0.9f).finishStroke()
        state = state.undo()
        assertTrue("the stroke after Clear goes first", state.strokes.isEmpty())
        state = state.undo()
        assertEquals(painted, state.strokes)
        state = state.undo().undo()
        assertFalse(state.canUndo)
        assertFalse(state.hasUnsavedStrokes)
    }

    private val picture = ImageBitmap(200, 200)

    @Test
    fun theMasksCrossAsksBeforePaintedStrokesAreLost() {
        var cancels = 0
        show({ Box(Modifier.fillMaxSize()) { MediaMaskCanvasOverlay("/a.png", loadBitmap = { picture }, onCancel = { cancels++ }, onExportMask = { true }) } }) {
            settleUntil { hasTag(MEDIA_MASK_CANVAS_TAG) }
            click(MediaMaskStrings.cancel(Locale.US))
            assertEquals("nothing painted: it closes at once", 1, cancels)
            dragAcrossTag(MEDIA_MASK_CANVAS_TAG, 60f)
            click(MediaMaskStrings.cancel(Locale.US))
            assertEquals("painted: it asks", 1, cancels)
            assertTrue(texts().toString(), has(MediaMaskStrings.discardTitle(Locale.US)))
            click(MediaMaskStrings.keepEditing(Locale.US))
            assertEquals(1, cancels)
            click(MediaMaskStrings.clear(Locale.US))
            click(MediaMaskStrings.undo(Locale.US))
            click(MediaMaskStrings.cancel(Locale.US))
            assertTrue("Undo brought the cleared strokes back, so leaving still asks", has(MediaMaskStrings.discardTitle(Locale.US)))
            click(MediaMaskStrings.discard(Locale.US))
            assertEquals(2, cancels)
        }
    }

    @Test
    fun clearSitsAwayFromUndoAndDone() {
        show({ Box(Modifier.fillMaxSize()) { MediaMaskCanvasOverlay("/a.png", loadBitmap = { picture }, onCancel = {}, onExportMask = { true }) } }) {
            settleUntil { hasTag(MEDIA_MASK_CANVAS_TAG) }
            val clear = boundsOf(MediaMaskStrings.clear(Locale.US))
            val undo = boundsOf(MediaMaskStrings.undo(Locale.US))
            val canvas = boundsOfTag(MEDIA_MASK_CANVAS_TAG)
            assertTrue("Clear is below the picture, Undo above it", clear.top >= canvas.bottom * context.resources.displayMetrics.density && undo.bottom <= canvas.top * context.resources.displayMetrics.density)
        }
    }

    // ---- Voice: the × and End call keep their distance ----

    @Test
    fun theDictationCrossEndsBeforeTheRecordingLabelBegins() {
        val snapshot = GlobalVoiceInputSnapshot(
            state = VoiceInputState(phase = VoicePhase.RECORDING),
            ownerKey = "composer",
            label = "Draft",
            isAvailable = true,
        )
        show({ Box(Modifier.width(411.dp)) { EdgeDictationPill(snapshot, expanded = true, expandedMaxWidth = 280.dp, onExpand = {}, onCollapse = {}, onCancel = {}, onFinish = {}, onRetry = {}) } }) {
            val cancel = boundsOfTag(EDGE_PILL_CANCEL_TAG)
            val collapse = boundsOfTag(EDGE_PILL_COLLAPSE_TAG)
            assertEquals(48f, cancel.width, 0.5f)
            assertTrue("gap ${collapse.left - cancel.right}dp", collapse.left - cancel.right >= 12f)
        }
    }

    @Test
    fun theCallPillKeepsMuteAndEndCallApart() {
        show({
            LiveCallPill(
                title = "Trip",
                snapshot = si.goat.mobile.features.voice.live.LiveVoiceV2UiSnapshot(sessionState = si.goat.mobile.features.voice.live.LiveVoiceV2SessionState.LISTENING),
                onExpand = {}, onToggleMute = {}, onEnd = {},
            )
        }) {
            val mute = boundsOfTag(LIVE_CALL_PILL_MUTE_TAG)
            val end = boundsOfTag(LIVE_CALL_PILL_END_TAG)
            assertTrue("gap ${end.left - mute.right}dp", end.left - mute.right >= 8f)
        }
    }

    // ---- Bot chat: one height for every dock ----

    @Test
    fun manyBotDocksAtOnceLeaveTheTranscriptItsRoom() {
        show({
            Column(Modifier.width(411.dp).height(800.dp)) {
                Box(Modifier.weight(1f).fillMaxWidth().testTag("transcript"))
                GoatBotChatDocksColumn(
                    hasOpenRequest = true,
                    notices = { repeat(6) { Box(Modifier.fillMaxWidth().height(160.dp)) } },
                    footer = { repeat(3) { Box(Modifier.fillMaxWidth().height(80.dp)) } },
                )
                Box(Modifier.fillMaxWidth().height(100.dp))
            }
        }) {
            val transcript = boundsOfTag("transcript")
            val docks = boundsOfTag(BOT_CHAT_DOCKS_TAG)
            assertTrue("transcript ${transcript.height}dp", transcript.height >= 120f)
            assertTrue("docks ${docks.height}dp", docks.height <= 800f - 120f - 100f)
        }
    }

    @Test
    fun bannersAboveAndDocksBelowTogetherStillLeaveTheTranscriptItsRoom() {
        show({
            Column(Modifier.width(411.dp).height(800.dp)) {
                GoatBotChatTopBanners { Box(Modifier.fillMaxWidth().height(500.dp)) }
                Box(Modifier.weight(1f).fillMaxWidth().testTag("transcript"))
                GoatBotChatDocksColumn(
                    hasOpenRequest = false,
                    notices = { repeat(6) { Box(Modifier.fillMaxWidth().height(160.dp)) } },
                    footer = { Box(Modifier.fillMaxWidth().height(60.dp)) },
                )
                Box(Modifier.fillMaxWidth().height(100.dp))
            }
        }) {
            val banners = boundsOfTag(BOT_CHAT_TOP_BANNERS_TAG)
            val transcript = boundsOfTag("transcript")
            assertTrue("banners ${banners.height}dp", banners.height <= 891f * 0.3f + 0.5f)
            assertTrue("transcript ${transcript.height}dp", transcript.height >= 120f)
        }
    }
}

