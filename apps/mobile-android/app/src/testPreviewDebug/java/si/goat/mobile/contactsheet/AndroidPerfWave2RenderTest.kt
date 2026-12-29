package si.goat.mobile.contactsheet

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.unit.dp
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.ToolOutputLink
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.face.BotFace
import si.goat.mobile.features.bots.face.BotFaceLibrary
import si.goat.mobile.features.bots.face.BotFaceLook
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.DeferredFoldStatusStore
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedRunFold
import si.goat.mobile.features.threads.detail.TurnItemLazyDetailState
import si.goat.mobile.features.threads.detail.TurnItemLazyDetailStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.io.File

/**
 * Headless Light + Dark Compose/Robolectric screenshots for Android Perf Wave 2 PR evidence:
 * populated [ThreadFeedList] (per-item store isolation across Message, WorkRow, RunFold) +
 * [BotFace] idle state when linked.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w393dp-h852dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AndroidPerfWave2RenderTest {
    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/wave2-evidence")

    @Before
    fun setUp() = resetStores()

    @After
    fun tearDown() {
        resetStores()
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    private fun resetStores() {
        TurnItemRichMetadataStore.clearForTests()
        TurnItemLazyDetailStore.clearForTests()
        DeferredFoldStatusStore.clearForTests()
        FeedRowFactsStore.clearForTests()
    }

    @Test
    fun renderHeadlessLightAndDarkThreadFeedAndBotHeader() {
        TurnItemRichMetadataStore.recordCheckpoint(
            ThreadFeedCheckpoint(runId = "run-wave2-1", fileCount = 5, additions = 198, deletions = 27),
        )
        TurnItemLazyDetailStore.put(
            "work-wave2-1",
            TurnItemLazyDetailState.Loaded(
                callText = "./gradlew :app:testPreviewDebugUnitTest --build-cache",
                outputText = "BUILD SUCCESSFUL in 42s",
                links = listOf(ToolOutputLink("https://trygoat.ai/perf/wave2", "Android Perf Wave 2 Report")),
            ),
        )

        val rows = listOf(
            ThreadFeedRow.Message(
                key = "msg-user-1",
                message = ThreadFeedMessage(
                    item = ThreadFeedItem(
                        id = "item-user-1",
                        kind = ThreadMessageKind.USER,
                        authorLabel = "Jun",
                        body = "Port iOS #7744 idle rest, guard background wake dialing, and isolate feed row recompositions.",
                        timestampLabel = "2m ago",
                    ),
                    runId = "run-wave2-1",
                    createdAt = 1_000L,
                ),
                showsAssistantMeta = false,
            ),
            ThreadFeedRow.RunFold(
                key = "fold-wave2-0",
                fold = ThreadFeedRunFold(
                    runId = "run-wave2-0",
                    createdAt = 1_200L,
                    hiddenEntryIds = setOf("a", "b", "c", "d"),
                    label = "Inspected lifecycle & motion clock",
                    deferredWork = true,
                ),
                expanded = false,
                checkpoint = ThreadFeedCheckpoint(runId = "run-wave2-0", fileCount = 2, additions = 44, deletions = 5),
            ),
            ThreadFeedRow.WorkRow(
                key = "work-wave2-1",
                activity = ThreadFeedActivity(
                    id = "work-wave2-1",
                    createdAt = 1_500L,
                    runId = "run-wave2-1",
                    kind = ThreadFeedItemKind.COMMAND_EXECUTION,
                    lifecycle = ThreadFeedLifecycle.COMPLETED,
                    label = "Run Android unit & Robolectric verification",
                    callText = "./gradlew :app:testPreviewDebugUnitTest --build-cache",
                    patchOmitted = true,
                ),
                expanded = true,
            ),
            ThreadFeedRow.Message(
                key = "msg-assistant-1",
                message = ThreadFeedMessage(
                    item = ThreadFeedItem(
                        id = "item-assistant-1",
                        kind = ThreadMessageKind.ASSISTANT,
                        authorLabel = "GOAT",
                        body = "Applied background wake guard + Power Saver parity, 60s BotFace idle rest, and per-item store scoping in `ThreadFeedList`.",
                        timestampLabel = "Just now",
                    ),
                    runId = "run-wave2-1",
                    createdAt = 2_000L,
                ),
                showsAssistantMeta = true,
            ),
        )

        val actions = ThreadFeedActions(
            onToggleRunFold = {},
            onToggleWorkGroup = {},
            onToggleWorkRow = { _, _ -> },
            onCopy = {},
            onRetryLoad = null,
            onRetryPending = {},
            onCancelPending = {},
            onEditPending = {},
            onFork = null,
            onOpenThread = null,
        )

        val bitmaps = listOf(false, true).map { dark ->
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            controller.get().setContent {
                GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                    val colors = GoatTheme.colors
                    val navigator = remember {
                        GoatNavigator(
                            GoatNavigationState(),
                            GoatDestinationRegistry().apply { register(GoatRouteName.Settings) { } },
                        )
                    }
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        GoatNavigationHost(navigator) {
                            Column(Modifier.fillMaxSize().background(colors.screen)) {
                                PerfWave2HeaderStrip(isDark = dark)
                                Box(Modifier.weight(1f).fillMaxWidth()) {
                                    ProvideRichContent(RichContentScope(PreviewGoatCoreClient(), "env-1", "thr-1", "Mac Studio")) {
                                        ThreadFeedList(
                                            rows = rows,
                                            presentation = ThreadContentPresentation.Ready(),
                                            listState = rememberLazyListState(),
                                            streamingState = mutableStateOf(""),
                                            actions = actions,
                                            hasFloatingChips = false,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
            ui.settle()
            val metrics = android.content.res.Resources.getSystem().displayMetrics
            val bitmap = ui.render(metrics.widthPixels, metrics.heightPixels)
            val themeName = if (dark) "dark" else "light"
            ui.writePng(bitmap, File(outputDir, "headless-android-perf-wave2-$themeName.png"))
            controller.pause().stop().destroy()
            bitmap
        }

        val lightFile = File(outputDir, "headless-android-perf-wave2-light.png")
        val darkFile = File(outputDir, "headless-android-perf-wave2-dark.png")
        assertTrue(lightFile.isFile && lightFile.length() > 10_000L)
        assertTrue(darkFile.isFile && darkFile.length() > 10_000L)
        assertFalse("Light and Dark renders must differ visually", bitmaps[0].sameAs(bitmaps[1]))
    }

    @Composable
    private fun PerfWave2HeaderStrip(isDark: Boolean) {
        val colors = GoatTheme.colors
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.groupedCard)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (BotFaceLibrary.isLinked) {
                BotFace(
                    look = BotFaceLook("goat", null, colors.foreground, colors.screen, isDark),
                    seed = "wave2-bot",
                    state = BotFaceState.IDLE,
                    size = 36.dp,
                    place = BotFacePlace.STILL,
                )
            }
            Column(modifier = Modifier.weight(1f)) {
                Text("Android Perf Wave 2 · Mac Studio", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text("Background wake guard · 60s BotFace idle rest · Per-row feed isolation", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
        }
    }
}
