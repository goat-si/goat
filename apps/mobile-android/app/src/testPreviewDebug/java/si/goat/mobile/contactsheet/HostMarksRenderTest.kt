package si.goat.mobile.contactsheet

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.unit.dp
import java.io.File
import kotlin.math.abs
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.models.PullRequestBadgeState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.theme.GoatMarkTheme
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.LocalGoatColors
import si.goat.mobile.designsystem.theme.LocalGoatMarks
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.marks.InlineMark
import si.goat.mobile.features.settings.pages.computerThemeTokens
import si.goat.mobile.features.settings.pages.safeThemeColor
import si.goat.mobile.features.settings.pages.selectedCustomTheme
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.LocalThreadRowSlots
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2PrControl
import si.goat.mobile.features.threads.list.ThreadListV2Row
import si.goat.mobile.features.threads.list.ThreadListV2RowVariant
import si.goat.mobile.features.threads.list.ThreadRowSlots
import si.goat.mobile.features.threads.list.resolveThreadStatusWord
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/** Headless renders of marks and arranged thread rows from an appearance as the computer sends it (iOS HostMarksRenderTests.swift). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w393dp-h420dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class HostMarksRenderTest {
    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/marks-evidence")

    @After fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    private fun appearance(shape: String, layout: String = "{}") = JSONObject(
        """{"themeMode":"system","themeId":"grove-notes","layout":@layout,"environmentTheme":{"id":"grove-notes","label":"Grove notes",
        "appearance":"light","colors":{"canvas":"#f4faf6","surface":"#f4faf6","surfaceRaised":"#ffffff","text":"#13251b","border":"#cfe0d5"},
        "variants":{"dark":{"canvas":"#0f1a14","surface":"#17251d","surfaceRaised":"#1f3127","text":"#e6f3ea","border":"#2d4437"}},
        "css":"body{display:none}","marks":{"shape":"@shape","intensity":"high","ranks":{"1":"#1d6b45"}}}}""".replace("@layout", layout).replace("@shape", shape),
    )

    /** The picture in Light and in Dark. */
    private fun write(name: String, appearance: JSONObject, content: @Composable () -> Unit): List<Bitmap> = listOf(false, true).map { dark ->
        val tokens = checkNotNull(computerThemeTokens(appearance, dark, phoneHasOwnTheme = false))
        val marks = GoatMarkTheme.decode(selectedCustomTheme(appearance), dark, ::safeThemeColor)
        val slots = ThreadRowSlots.from(appearance.optJSONObject("layout")?.opt("sidebarRowSlots"))
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                CompositionLocalProvider(LocalGoatColors provides tokens, LocalGoatMarks provides marks, LocalThreadRowSlots provides slots) {
                    MaterialTheme(tokens.toMaterialColorScheme()) {
                        GoatNavigationHost(remember { GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.Settings) { } }) }) {
                            Column(Modifier.fillMaxSize().background(tokens.screen)) { content() }
                        }
                    }
                }
            }
        }
        ui.settle()
        val metrics = android.content.res.Resources.getSystem().displayMetrics
        val picture = ui.render(metrics.widthPixels, metrics.heightPixels)
        ui.writePng(picture, File(outputDir, "headless-android-@name-@theme.png".replace("@name", name).replace("@theme", if (dark) "dark" else "light")))
        controller.pause().stop().destroy()
        picture
    }

    private fun count(color: Color, picture: Bitmap): Int {
        val pixels = IntArray(picture.width * picture.height)
        picture.getPixels(pixels, 0, picture.width, 0, 0, picture.width, picture.height)
        val wanted = color.toArgb()
        return pixels.count { pixel -> listOf(16, 8, 0).all { abs((pixel shr it and 0xFF) - (wanted shr it and 0xFF)) <= 6 } }
    }

    @Test fun aReplyWithMarksInTheComputersTheme() {
        val pictures = write("marks-reply", appearance("highlighter")) { RichMarkdownDocument(REPLY, Modifier.padding(16.dp)) }
        pictures.zip(listOf(false, true)) { picture, dark ->
            for (tone in InlineMark.Tone.entries - InlineMark.Tone.NEUTRAL) {
                assertTrue("@tone, dark: @dark".replace("@tone", tone.wireName).replace("@dark", "$dark"), count(GoatMarkTheme.stockColor(tone, dark), picture) > 1500)
            }
            assertTrue("the theme's own rank color", count(Color(0xFF1D6B45), picture) > 400)
        }
    }

    @Test fun everyShapeIsDrawn() {
        for (shape in listOf("highlighter", "plate", "band", "pill", "underline")) {
            val text = "$shape: the result is :mark[ready to ship today, on both phones and tablets]{rank=1 tone=good}, with :mark[one note]{rank=2 tone=warn}."
            val pictures = write("marks-$shape", appearance(shape)) { RichMarkdownDocument(text, Modifier.padding(16.dp)) }
            pictures.zip(listOf(false, true)) { picture, dark ->
                for (tone in listOf(InlineMark.Tone.GOOD, InlineMark.Tone.WARN)) {
                    assertTrue("$shape $tone, dark: $dark", count(GoatMarkTheme.stockColor(tone, dark), picture) > 300)
                }
            }
        }
    }

    @Test fun threadRowsInTheComputersArrangement() {
        val layout = """{"sidebarRowSlots":{"top":["projectIcon","projectName","spacer","time"],"middle":["title:wrap"],"bottom":["environment:wide","spacer","terminals","pullRequest","agents"],"hidden":["branch"]}}"""
        val arranged = appearance("plate", layout)
        assertNotNull(ThreadRowSlots.from(arranged.getJSONObject("layout").opt("sidebarRowSlots")))
        write("rows-today", appearance("plate")) { Rows() }
        val slotted = write("rows-arranged", arranged) { Rows() }
        // Approval shows although no slot names a status.
        val tokens = checkNotNull(computerThemeTokens(arranged, darkTheme = false, phoneHasOwnTheme = false))
        // What follows a spacer reaches the end of the row: the last 100 pixels before its margin hold the agent and the status.
        val end = Bitmap.createBitmap(slotted[0], slotted[0].width - 148, 0, 100, 660)
        assertTrue("the end of the rows is empty", count(tokens.screen, end) < end.width * end.height - 1500)
        assertTrue(count(tokens.warning, slotted[0]) > 60)
    }

    /** The status keeps its whole width beside names that would fill the row. */
    @Test
    @Config(qualifiers = "w360dp-h420dp-xxhdpi")
    fun aStatusKeepsItsRoomOnANarrowPhone() {
        val layouts = listOf(
            """{"top":["title"],"middle":["projectName"]}""",
            """{"top":["title","projectName","environment","pullRequest"]}""",
            """{"top":["projectName","spacer","environment","pullRequest","agents"],"middle":["title"]}""",
        )
        val counts = layouts.mapIndexed { index, slots ->
            val look = appearance("plate", """{"sidebarRowSlots":$slots}""")
            val picture = write("rows-narrow-$index", look) { Rows(project = "a project with a very long name", machine = "Mac Studio in the office upstairs", pullRequestOnAll = true) }[0]
            count(checkNotNull(computerThemeTokens(look, darkTheme = false, phoneHasOwnTheme = false)).warning, picture)
        }
        assertTrue("$counts", counts.first() > 60 && counts.all { it == counts.first() })
    }

    @Composable
    private fun Rows(project: String = "goat", machine: String = "Mac Studio", pullRequestOnAll: Boolean = false) {
        val pullRequest = ThreadListV2PrControl(
            label = "7244", state = PullRequestBadgeState.OPEN, isDraft = false, isStack = false, number = 7244, linkedCount = 1, opensList = false, route = GoatRoute.Settings,
        )
        listOf(
            "Bring marks and row slots to the phone apps" to ThreadListStatus.READY,
            "Check the release notes before Friday" to ThreadListStatus.APPROVAL,
            "Sort the crash reports" to ThreadListStatus.WORKING,
        ).forEachIndexed { index, (title, status) ->
            ThreadListV2Row(
                entry = ThreadListV2Entry.ThreadRow(
                    thread = ThreadSummary(id = "t$index", title = title, projectName = "goat", environmentName = "Mac Studio", updatedRelativeLabel = "12m", environmentId = "studio"),
                    variant = ThreadListV2RowVariant.CARD, status = status, statusWord = resolveThreadStatusWord(status), workingDurationLabel = null,
                    isUnread = false, isWoke = false, isPinned = index == 0, isSnoozed = false, snoozeWakeLabel = null, timeLabel = "12m", depth = 0,
                    providerId = "claudeAgent", providerHistory = emptyList(), folderAndOriginLabel = project, hasProject = true, lastError = null,
                    searchExcerpt = null, showWorktreeGlyph = false, prControl = pullRequest.takeIf { index == 0 || pullRequestOnAll }, machineLabel = machine,
                    hasQueuedMessages = false, showTrailingDivider = true,
                ),
                onOpenThread = {}, onOpenPullRequest = {}, onDismissWoke = null,
            )
        }
    }

    private companion object {
        val REPLY = """
            ## Release check

            The build is :mark[ready to ship]{rank=1 tone=good}. :mark[배포는 오늘 오후 3시]{rank=2}에 시작합니다.

            - :mark[Two **flaky** tests]{rank=1 tone=warn} need a look
            - :mark[Rollback needs [a manual step](https://goat.si)]{rank=1 tone=danger}

            > :mark[Rule]{rank=1} in a quote, :mark[a detail]{rank=3} beside it

            Code stays as typed: BT:mark[x]{rank=1}BT

            | Check | Result |
            | --- | --- |
            | Tests | :mark[passed]{rank=1 tone=good} |
            | Size | :mark[+4 MB]{rank=2 tone=warn} |
        """.trimIndent().replace("BT", "\u0060")
    }
}
