package si.goat.mobile.features.settings.bot.connectapps

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Rect
import java.util.Locale
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.bots.tab.BotsTabHeaderTitle
import si.goat.mobile.features.bots.tab.BotsTabHeaderTrailing
import si.goat.mobile.navigation.WorkspaceTabHeader

/** The Bots header on one row: account, computers, search, Connect apps, New bot. Measured, not guessed. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w360dp-h640dp-xhdpi")
class BotsHeaderLayoutTest {
    private var screen: TestScreen? = null
    private val language = Locale.getDefault()

    @Before fun english() = Locale.setDefault(Locale.ENGLISH)

    @After
    fun tearDown() {
        screen?.close()
        Locale.setDefault(language)
        RuntimeEnvironment.setFontScale(1f)
    }

    private fun header(width: Int, scale: Float, machine: String? = null, online: Int = 20, total: Int = 21, dot: Boolean = true, dark: Boolean = false): TestScreen {
        RuntimeEnvironment.setQualifiers("+w${width}dp-h640dp")
        RuntimeEnvironment.setFontScale(scale)
        screen?.close()
        return TestScreen(dark) {
            WorkspaceTabHeader(
                title = "Bots", accountInitial = "J", onOpenAccount = {},
                trailingAction = { BotsTabHeaderTrailing(onSearch = {}, showReauthDot = dot, onConnectApps = {}, onClick = {}) },
                titleSlot = { BotsTabHeaderTitle(machine, online, total, 0, active = machine != null, onClick = {}) },
            )
        }.also { screen = it }
    }

    @Test
    fun everythingFitsOnOneRowAtEveryWidthAndTextSize() {
        val report = StringBuilder()
        for (width in listOf(360, 412)) for (scale in listOf(1f, 1.3f, 1.5f, 2f)) for (machine in listOf(null, "Mac Studio", "준의 아주 긴 이름을 가진 MacBook Pro 16인치")) {
            val ui = header(width, scale, machine)
            val pillName = if (machine == null) "All machines, 20 of 21 connected" else "$machine, connected"
            val row = listOf("Account menu", pillName, "Search bots", "Connect apps, sign-in needed", "New bot").map { it to ui.bounds(it) }
            val where = "$width dp, text $scale, ${machine ?: "all"}"
            row.forEach { (name, box) ->
                assertTrue("$name is a full touch target at $where: $box", box.width >= 48f && box.height >= 48f)
                assertTrue("$name is on screen at $where: $box", box.left >= 0f && box.right <= width)
            }
            row.zipWithNext { (a, first), (b, second) -> assertTrue("$a and $b do not overlap at $where: $first $second", first.right <= second.left + 0.5f) }
            val tops = row.map { it.second.center.y }
            assertTrue("One row at $where: $tops", tops.max() - tops.min() <= 1f)
            val words = ui.textLayout(machine ?: "20/21")
            assertEquals("One line at $where", 1, words.lineCount)
            if (machine == null) assertFalse("The count is never cut at $where", ui.isCut("20/21"))
            val pill: Rect = row[1].second
            report.append("%-52s pill %5.1f dp, text %5.1f dp%s\n".format(where, pill.width, words.size.width / ui.density, if (words.isLineEllipsized(0)) ", shortened" else ""))
            if (scale == 1f || scale == 1.5f) ui.capture("header-$width-$scale-${if (machine == null) "all" else if (machine.length > 12) "long" else "short"}")
        }
        for (width in listOf(360, 412)) header(width, 1f, dark = true).capture("header-$width-1.0-all-dark")
        println(report)
        System.getenv("GOAT_RENDER_DIR")?.let { java.io.File(it, "header-measures.txt").apply { parentFile?.mkdirs() }.writeText(report.toString()) }
    }

    @Test
    fun theShortNameOfOneComputerIsWholeAtNormalText() {
        val ui = header(360, 1f, "Mac Studio")
        assertFalse(ui.isCut("Mac Studio"))
        assertFalse("A chosen computer shows no count", ui.has("20/21"))
    }

    @Test
    fun koreanSaysWhatTheCountMeans() {
        Locale.setDefault(Locale.KOREAN)
        RuntimeEnvironment.setQualifiers("+ko")
        val ui = header(360, 1f)
        assertTrue("${ui.texts()}", ui.has("전체 기기, 21대 중 20대 연결됨") && ui.has("앱 연결") && ui.has("봇 검색"))
        ui.capture("header-ko")
    }

    @Test
    fun theDotShowsOnlyWhenAnAppNeedsASignIn() {
        assertTrue(header(360, 1f, dot = false).canClick("Connect apps"))
        val ui = header(360, 1f, dot = true)
        assertTrue(ui.canClick("Connect apps, sign-in needed") && !ui.canClick("Connect apps"))
    }

    @Test
    fun aComputerThatIsOffSaysSo() {
        val ui = header(360, 1f, "Mac Studio", online = 0)
        assertTrue("${ui.texts()}", ui.has("Mac Studio, offline"))
    }

    @Test
    fun theSearchButtonTurnsIntoCancel() {
        var open by mutableStateOf(false)
        screen = TestScreen { BotsTabHeaderTrailing(searchOpen = open, onSearch = { open = !open }, onConnectApps = {}, onClick = {}) }
        val ui = checkNotNull(screen)
        ui.click("Search bots")
        assertTrue(open && ui.canClick("Cancel search"))
        ui.click("Cancel search")
        assertFalse(open)
    }
}
