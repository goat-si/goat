package si.goat.mobile.contactsheet

import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.chat.GoatBotApprovalKind
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotComposerBar
import si.goat.mobile.features.bots.chat.GoatBotComposerMenuAction
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotLoadState
import si.goat.mobile.features.bots.chat.UnconfiguredGoatBotFullService
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.features.threads.detail.ThreadComposerBar
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.navigation.WorkspaceTabHeader
import androidx.compose.runtime.CompositionLocalProvider

/**
 * Focused Robolectric Compose tests verifying:
 * - Unified single-row GoatComposerCapsule in ThreadComposerBar (Ask anything / Decline with feedback,
 *   Stop/Send toggle when streaming vs typing, zero legacy "Message GOAT 2" text).
 * - Unified single-row GoatComposerCapsule in GoatBotComposerBar (Ask anything / Decline with feedback,
 *   compact model trigger, + menu, Send action).
 * - WorkspaceTabHeader + GoatHeaderCircleButton circular plus action geometry above opaque body.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ComposerCapsuleAndHeaderRobolectricTest {

    private val driver = ComposeWindowDriver()

    private fun removeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        driver.rootViews().forEach { view -> runCatching { remove.invoke(global, view, true) } }
    }

    @Before
    fun setUp() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
        ShadowTrace.setEnabled(false)
    }

    @After
    fun tearDown() {
        removeWindows()
        ShadowChoreographer.reset()
        ShadowTrace.reset()
    }

    @Test
    fun threadComposerBotComposerAndHeaderCircleRenderInSingleRowCapsuleContract() {
        val sonnet = ComposerModelOption(
            id = "claude-sonnet-4",
            label = "Claude Sonnet 4",
            provider = "Anthropic",
            efforts = listOf("Standard", "High"),
            modes = listOf("Code", "Plan"),
        )
        val selection = ComposerSelection(
            modelId = sonnet.id,
            modelLabel = sonnet.label,
            effort = "High",
            mode = "Code",
        )
        var threadState by mutableStateOf(
            ThreadUiState(
                threadId = "t-1",
                hasSnapshot = true,
                isStreaming = true,
                composerSelection = selection,
                availableModels = listOf(sonnet),
            ),
        )
        var threadPendingApproval by mutableStateOf(false)
        var botPendingApproval by mutableStateOf(false)
        var plusClicks = 0
        var mode by mutableStateOf("thread")

        val botVm = GoatBotFullViewModel(UnconfiguredGoatBotFullService())
        val previewClient = PreviewGoatCoreClient()
        val draftStore = ThreadDraftStore()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        try {
            activity.setContent {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                    if (mode == "detail") {
                        ThreadDetailScreen(
                            threadId = "thread-m3b",
                            coreClient = previewClient,
                            onNavigateBack = {},
                            draftStore = draftStore,
                        )
                    } else {
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .background(GoatTheme.colors.screen),
                    ) {
                        WorkspaceTabHeader(
                            title = "Bots",
                            accountInitial = "G",
                            onOpenAccount = {},
                            trailingAction = {
                                GoatHeaderCircleButton(
                                    icon = Icons.Outlined.Add,
                                    contentDescription = "New bot",
                                    onClick = { plusClicks++ },
                                )
                            },
                        )
                        Box(
                            modifier = Modifier
                                .weight(1f)
                                .fillMaxWidth()
                                .background(GoatTheme.colors.screen),
                        )
                        if (mode == "thread") {
                            ThreadComposerBar(
                                state = threadState,
                                onDraftChange = { threadState = threadState.copy(draftText = it) },
                                onSend = {},
                                onStop = {},
                                onOpenModelPicker = {},
                                onOpenAttachPicker = {},
                                onRemoveAttachment = {},
                                hasPendingApproval = threadPendingApproval,
                            )
                        } else {
                            val snap = GoatBotFullSnapshot(
                                botName = "GOAT Bot",
                                machineName = "Mac Studio",
                                isOnline = true,
                                entries = emptyList(),
                                routines = emptyList(),
                                availableModels = listOf(sonnet),
                                selectedModel = selection,
                            )
                            val rows = if (botPendingApproval) {
                                listOf(
                                    GoatBotChatRow.Item(
                                        entry = GoatBotEntry.Approval(
                                            id = "appr-bot",
                                            createdAtMillis = 1L,
                                            request = GoatBotApprovalRequest(
                                                requestId = "req-bot",
                                                kind = GoatBotApprovalKind.COMMAND,
                                                detail = "pwd",
                                            ),
                                        ),
                                        position = GoatBotGroupPosition.SINGLE,
                                        showReceipt = false,
                                    ),
                                )
                            } else {
                                emptyList()
                            }
                            GoatBotComposerBar(
                                state = GoatBotFullUiState(
                                    loadState = GoatBotLoadState.Loaded(snap),
                                    rows = rows,
                                    composerMenuActions = listOf(GoatBotComposerMenuAction.PHOTO_LIBRARY),
                                ),
                                botName = "GOAT Bot",
                                viewModel = botVm,
                            )
                        }
                    }
                    }
                }
                }
            }
            driver.settle()

            // Header circular + action is reachable and meets 48dp touch bounds.
            val plusRect = requireBounds("New bot")
            assertTrue("New bot width >= 48dp", plusRect.width >= 96f)
            assertTrue("New bot height >= 48dp", plusRect.height >= 96f)
            driver.click("New bot")
            assertEquals(1, plusClicks)

            // ThreadComposerBar: single-row compact mode with Ask anything & Stop run while streaming.
            driver.assertShows("Ask anything")
            driver.assertShows("Add attachment")
            driver.assertShows("Stop run")
            assertTrue(allLabels().none { it.contains("Message GOAT 2") })
            val attachRect = requireBounds("Add attachment")
            val stopRect = requireBounds("Stop run")
            val modelRect = requireBounds("Model Claude Sonnet 4")
            // Single-row alignment: attach, model trigger, and action share the same vertical band.
            assertEquals(attachRect.center.y, stopRect.center.y, 4f)
            assertEquals(attachRect.center.y, modelRect.center.y, 4f)
            assertTrue(attachRect.right <= modelRect.left + 1f)
            assertTrue(modelRect.right <= stopRect.left + 1f)

            // Pending approval switches placeholder to Decline with feedback.
            threadPendingApproval = true
            driver.settle()
            driver.assertShows("Decline with feedback")

            // Typing while streaming switches Stop run to Send message.
            threadState = threadState.copy(draftText = "Steer note")
            driver.settle()
            driver.assertShows("Send message")

            // Switch to GoatBotComposerBar: single-row capsule with Ask anything, then Decline with feedback.
            mode = "bot"
            driver.settle()
            driver.assertShows("Ask anything")
            driver.assertShows("Add to message")
            driver.assertShows("Send message")
            val botAttachRect = requireBounds("Add to message")
            val botModelRect = requireBounds("Model Claude Sonnet 4")
            val botSendRect = requireBounds("Send message")
            assertEquals(botAttachRect.center.y, botSendRect.center.y, 4f)
            assertEquals(botAttachRect.center.y, botModelRect.center.y, 4f)

            botPendingApproval = true
            driver.settle()
            driver.assertShows("Decline with feedback")

            // Full ThreadDetailScreen: approval decline switches placeholder to Ask anything,
            // question collapse works, / and @ popovers open, and draft persists in ThreadDraftStore.
            mode = "detail"
            driver.settle()
            driver.assertShows("Decline with feedback")
            driver.click("Collapse user input")
            driver.assertShows("Expand user input")
            driver.click("Decline")
            driver.assertShows("Ask anything")
            driver.setText("Ask anything", "/model")
            driver.assertShows("Switch model")
            // No provider of this thread offers Plan, and a host refuses it then (FR-10).
            driver.setText("Ask anything", "/plan")
            driver.assertAbsent("Switch to plan mode")
            driver.setText("Ask anything", "@")
            driver.assertShows("Dismiss suggestions")
            assertEquals("@", draftStore.get(previewClient.threadKey("host-mac-lan", "thread-m3b")).draftText)
        } finally {
            controller.pause().stop().destroy()
            removeWindows()
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is android.view.ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun allLabels(): List<String> = driver.rootViews().flatMap(::composeRoots).flatMap { owner ->
        owner.measureAndLayoutForTest()
        owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true).flatMap { driver.labelsOf(it) }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun requireBounds(label: String): Rect {
        val match = driver.rootViews().flatMap(::composeRoots).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }.firstOrNull { node ->
            val labels = driver.labelsOf(node)
            val editable = node.config.getOrNull(SemanticsProperties.EditableText)?.text
            labels.any { it == label || it.contains(label) } || editable == label
        }
        assertNotNull("Expected node with label '$label' on screen", match)
        return match!!.boundsInWindow
    }
}
