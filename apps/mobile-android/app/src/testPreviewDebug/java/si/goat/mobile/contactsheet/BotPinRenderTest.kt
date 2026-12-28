package si.goat.mobile.contactsheet

import android.content.res.Resources
import android.provider.Settings
import android.view.View
import androidx.activity.ComponentActivity
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.components.GoatMenuPanel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.BotRosterCore
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.chat.BotPinSwitchCard
import si.goat.mobile.features.bots.tab.BotPinOffer
import si.goat.mobile.features.bots.tab.BotPinSwitch
import si.goat.mobile.features.bots.tab.BotsRosterContent
import si.goat.mobile.features.bots.tab.botPinMenuItems
import si.goat.mobile.features.bots.tab.botPinOffer

/** Pinning a bot with a long press, TalkBack or the switch on its page. Writes pictures of each state to build/outputs/bot-pin. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "ko-w411dp-h891dp-xhdpi")
class BotPinRenderTest {
    private val names = listOf("GOAT", "codexclaw", "게임", "ima2-gen", "팬텀", "Release notes and changelog helper", "QA", "Docs")

    private fun bots(count: Int, unread: Set<Int> = setOf(0)) = (0 until count).map {
        BotRosterEntry(
            "b$it", names[it], isMain = it == 0, unread = it in unread, avatar = listOf("goat", "squircle", "round", "cloud", "ghost")[it % 5],
            avatarColor = listOf(null, "#C99A3F", "#64748B", "#6750C8", "#B0538A")[it % 5],
            latestAnswer = if (it == 0) null else "코디네이터 소식이에요. 새 Nightly 2026.12.29 배포를 마쳤고 모든 확인이 끝났어요.", lastActivityAtMs = 1_000L - it,
        )
    }

    private inner class Screen(count: Int, pinned: List<Int>, unread: Set<Int> = setOf(0), dark: Boolean = false, scale: Float = 1f, val canOpen: Boolean = true) {
        val all = bots(count, unread)
        var pins by mutableStateOf(pinned.map { "b$it" })
        val opened = mutableListOf<String>()
        private val paced = ComposeWindowDriver()
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val host = DeterministicComposeHost(controller.get()) { Frame(dark, scale) { Roster() } }
        val ui = ComposeWindowDriver(host.clock)
        val sections get() = BotRosterCore.sections(all, pins, false)

        init {
            ui.settle()
        }

        @Composable private fun Frame(dark: Boolean, scale: Float, content: @Composable () -> Unit) = GoatNativeTheme(darkTheme = dark) {
            val density = LocalDensity.current
            CompositionLocalProvider(LocalDensity provides Density(density.density, scale)) {
                Box(Modifier.fillMaxSize().background(GoatTheme.colors.screen)) { content() }
            }
        }

        @Composable private fun Roster() = BotsRosterContent(
            sections, "Mac", 2_000L, false, canOpenBot = canOpen, onOpen = { opened += it.id }, onToggleShowAll = {},
            onPin = { change(it, true) }, onUnpin = { change(it, false) },
        )

        private fun change(bot: BotRosterEntry, pinned: Boolean) { BotRosterCore.changePin(all, pins, bot.id, pinned)?.let { pins = it } }

        fun shot(name: String) {
            val metrics = Resources.getSystem().displayMetrics
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File("build/outputs/bot-pin/$name.png"))
        }

        /** The composition goes first, or its faces keep asking a stopped clock for frames in the next test. */
        fun close() {
            controller.get().setContentView(View(controller.get()))
            paced.settle(32)
            host.dispose()
            controller.pause().stop().destroy()
        }
    }

    private fun screen(count: Int, pinned: List<Int>, canOpen: Boolean = true, unread: Set<Int> = setOf(0), check: Screen.() -> Unit) {
        val screen = Screen(count, pinned, unread, canOpen = canOpen)
        try { screen.check() } finally { screen.close() }
    }

    @Test fun aLongPressOpensAMenuThatPins() = screen(5, listOf(1, 2)) {
        assertFalse("Nothing about pins shows before", ui.shows("고정") || ui.shows("고정 해제"))
        ui.longClick("팬텀")
        assertTrue(ui.shows("고정"))
        assertTrue(opened.isEmpty())
        ui.click("고정")
        assertEquals(listOf("b1", "b2", "b4"), pins)
        assertFalse(ui.describeClickables().contains("고정 해제"))
    }

    @Test fun aLongPressOnAPinnedBotUnpinsIt() = screen(5, listOf(1, 2)) {
        ui.longClick("codexclaw")
        ui.click("고정 해제")
        assertEquals(listOf("b2"), pins)
        assertTrue(sections.unpinned.any { it.id == "b1" })
    }

    @Test fun theMainBotOffersNothing() = screen(5, listOf(1)) {
        assertNull(botPinOffer(all[0], sections))
        assertFalse(ui.hasLongClick("GOAT"))
        assertEquals(emptyList<String>(), ui.customActions("GOAT"))
        ui.clickContaining("GOAT")
        assertEquals(listOf("b0"), opened)
    }

    @Test fun talkBackPinsWithoutTheMenu() = screen(5, listOf(1)) {
        assertEquals(listOf("고정"), ui.customActions("팬텀"))
        ui.runCustomAction("팬텀", "고정")
        assertEquals(listOf("b1", "b4"), pins)
        assertEquals(listOf("고정 해제"), ui.customActions("팬텀"))
    }

    @Test fun aFullStripSaysWhyNothingMoreCanBePinned() = screen(8, listOf(1, 2, 3, 4, 5)) {
        assertFalse(sections.canPinMore)
        val left = sections.unpinned.first()
        assertEquals("TalkBack hears no action that does nothing", emptyList<String>(), ui.customActions(left.name))
        ui.longClick(left.name)
        assertTrue(ui.shows("봇을 6개까지 고정할 수 있어요. 먼저 하나를 고정 해제해 주세요."))
        assertEquals(5, pins.size)
    }

    @Test fun facesStayInLineWithAndWithoutUnread() {
        fun places(unread: Set<Int>): List<Pair<Float, Float>> {
            var found = emptyList<Pair<Float, Float>>()
            screen(5, listOf(1, 2), unread = unread) { found = listOf("GOAT", "codexclaw", "게임").map { ui.bounds(it).let { b -> b.top to b.bottom } } }
            return found
        }
        val some = places(setOf(0))
        assertEquals("One line for all", 1, some.toSet().size)
        assertEquals("The same line without a new message", some, places(emptySet()))
    }

    @Test fun withoutAnimationsABotIsInPlaceAtOnce() {
        val resolver = Robolectric.buildActivity(ComponentActivity::class.java).get().contentResolver
        Settings.Global.putFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 0f)
        try {
            screen(5, listOf(1)) {
                ui.runCustomAction("팬텀", "고정", settleMillis = 32)
                val after = ui.bounds("팬텀")
                ui.settle()
                assertEquals(ui.bounds("팬텀"), after)
            }
        } finally {
            Settings.Global.putFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f)
        }
    }

    @Test fun pictures() {
        File("build/outputs/bot-pin").deleteRecursively()
        for (dark in listOf(false, true)) {
            val theme = if (dark) "dark" else "light"
            fun take(name: String, count: Int, pinned: List<Int>, scale: Float = 1f, prepare: Screen.() -> Unit = {}) {
                val screen = Screen(count, pinned, dark = dark, scale = scale)
                try { screen.prepare(); screen.shot("$name-$theme") } finally { screen.close() }
            }
            take("pinned-0", 5, emptyList())
            take("pinned-1", 5, listOf(1))
            take("pinned-2", 5, listOf(1, 2))
            take("pinned-3", 6, listOf(1, 2, 3))
            take("pinned-full-long-name", 8, listOf(1, 2, 3, 5, 6))
            take("large-text", 6, listOf(1, 2, 5), scale = 2f)
            card("switch-$theme", dark, switches)
            card("menu-contents-$theme", dark, menus)
        }
        assertEquals(16, File("build/outputs/bot-pin").listFiles().orEmpty().count { it.extension == "png" && it.length() > 0 })
    }

    private val switches: @Composable () -> Unit = {
        BotPinSwitchCard(BotPinSwitch(isPinned = false, fullAt = null) {})
        BotPinSwitchCard(BotPinSwitch(isPinned = true, fullAt = null) {})
        BotPinSwitchCard(BotPinSwitch(isPinned = false, fullAt = 6) {})
    }

    /** What the long press shows. A popup window is not drawn without a screen, so its contents have a picture of their own. */
    private val menus: @Composable () -> Unit = {
        listOf(BotPinOffer(pins = true), BotPinOffer(pins = false), BotPinOffer(pins = true, fullAt = 6)).forEach { offer ->
            Surface(Modifier.width(280.dp), RoundedCornerShape(14.dp), GoatTheme.colors.card, border = BorderStroke(1.dp, GoatTheme.colors.border)) {
                // The popup, which is not drawn here, adds this room above and below its items.
                Column(Modifier.padding(vertical = 8.dp)) { GoatMenuPanel(botPinMenuItems(offer) {}, onDismissRequest = {}, title = null) }
            }
        }
    }

    private fun card(name: String, dark: Boolean, content: @Composable () -> Unit) {
        val paced = ComposeWindowDriver()
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val host = DeterministicComposeHost(controller.get()) {
            GoatNativeTheme(darkTheme = dark) {
                Column(Modifier.fillMaxSize().background(GoatTheme.colors.screen).padding(16.dp), Arrangement.spacedBy(16.dp)) { content() }
            }
        }
        val ui = ComposeWindowDriver(host.clock)
        ui.settle()
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File("build/outputs/bot-pin/$name.png"))
        controller.get().setContentView(View(controller.get()))
        paced.settle(32)
        host.dispose()
        controller.pause().stop().destroy()
    }
}
