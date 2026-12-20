package si.goat.mobile.gallery

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Search
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatHeaderMenuButton
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatMenuGroup
import si.goat.mobile.designsystem.components.GoatMenuPanel
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * The shared header menu (RN AppBarMenu, iOS toolbar Menu): inline sections with headings, check
 * marks, a submenu with a back row, destructive rows, and closing on choice. Also the header circle
 * button's selected and destructive states. Renders the open menu in Light and Dark for evidence.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class GoatMenuTest {

    private val host = ComponentHost()
    private val outputDir = File("build/outputs/header-menu")
    private val chosen = mutableListOf<String>()

    @After
    fun tearDown() = host.close()

    private fun SemanticsNode.labels(): List<String> =
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }

    private fun find(label: String): SemanticsNode? =
        host.windowNodes().firstOrNull { n -> n.labels().any { it == label } }

    private fun node(label: String): SemanticsNode =
        find(label) ?: throw AssertionError("no '$label' in ${host.windowNodes().map { it.labels() }}")

    private fun click(label: String) {
        assertTrue(node(label).config[SemanticsActions.OnClick].action!!.invoke())
        host.settle(400)
    }

    private fun items() = listOf(
        GoatMenuAction("copy", "Copy link", { chosen += "copy" }, icon = Icons.Rounded.Link, subtitle = "Share this thread"),
        GoatMenuAction("archived", "Show archived", { chosen += "archived" }, selected = true),
        GoatMenuGroup(
            id = "sort",
            title = "Sort",
            inline = true,
            items = listOf(
                GoatMenuAction("newest", "Newest first", { chosen += "newest" }, selected = true),
                GoatMenuAction("oldest", "Oldest first", { chosen += "oldest" }),
            ),
        ),
        GoatMenuGroup(
            id = "open",
            title = "Open in",
            items = listOf(
                GoatMenuAction("files", "Files", { chosen += "files" }),
                GoatMenuAction("terminal", "Terminal", { chosen += "terminal" }, enabled = false),
            ),
        ),
        GoatMenuAction("delete", "Delete thread", { chosen += "delete" }, icon = Icons.Rounded.Delete, destructive = true),
    )

    @Test
    fun headerMenuAndButtonStatesBehaveAndRender() {
        outputDir.mkdirs()
        menuRowsBehave()
        headerButtonStates()
        // Last: the popup itself. Robolectric neither updates nor draws popup windows after they open,
        // so the popup is only opened here; the rows' behaviour and renders come from the panel.
        for (dark in listOf(false, true)) {
            ComponentHost().use { popupHost ->
                popupHost.show(darkTheme = dark) {
                    Box(Modifier.fillMaxWidth().height(640.dp), contentAlignment = Alignment.TopEnd) {
                        GoatHeaderMenuButton(Icons.Rounded.MoreHoriz, "Thread actions", items(), title = "Thread")
                    }
                }
                fun popupNode(label: String) = popupHost.windowNodes().firstOrNull { n -> n.labels().contains(label) }
                assertNull("closed menu shows no rows", popupNode("Copy link"))
                assertTrue(popupNode("Thread actions")!!.config[SemanticsActions.OnClick].action!!.invoke())
                popupHost.settle(400)
                listOf("Thread", "Copy link", "Sort", "Open in", "Delete thread").forEach {
                    assertTrue("open menu shows $it", popupNode(it) != null)
                }
            }
        }
    }

    private fun menuRowsBehave() {
        // Evidence: the panel inside the popup's chrome (card colour, hairline border, 14dp corners).
        for (dark in listOf(false, true)) {
            host.show(darkTheme = dark) {
                val colors = GoatTheme.colors
                val shape = RoundedCornerShape(14.dp)
                Box(Modifier.padding(24.dp)) {
                    GoatMenuPanel(
                        items(),
                        onDismissRequest = {},
                        title = "Thread",
                        modifier = Modifier
                            .width(260.dp)
                            .shadow(8.dp, shape)
                            .background(colors.card, shape)
                            .border(1.dp, colors.border, shape)
                            .padding(vertical = 8.dp),
                    )
                }
            }
            val theme = if (dark) "dark" else "light"
            ComponentHost.writePng(host.renderContent(), File(outputDir, "a4-header-menu-panel-$theme.png"))
        }
        var dismissed = 0
        host.show(darkTheme = false) { GoatMenuPanel(items(), onDismissRequest = { dismissed++ }, title = "Thread") }
        // Inline section heading, check marks, subtitle and the submenu row.
        listOf("Thread", "Copy link", "Share this thread", "Sort", "Newest first", "Oldest first", "Open in", "Delete thread")
            .forEach { node(it) }
        assertTrue(node("Sort").config.getOrNull(SemanticsProperties.Heading) != null)
        assertEquals(true, node("Newest first").config.getOrNull(SemanticsProperties.Selected))
        assertEquals(null, node("Oldest first").config.getOrNull(SemanticsProperties.Selected))
        assertEquals("Submenu", node("Open in").config.getOrNull(SemanticsProperties.StateDescription))
        assertTrue("rows keep 48dp", node("Oldest first").size.height / host.density >= 47.5f)
        // Choosing an action closes the menu, then runs it.
        click("Copy link")
        assertEquals(listOf("copy"), chosen)
        assertEquals(1, dismissed)
        // A submenu replaces the rows and has a way back; a disabled row does not act.
        click("Open in")
        node("Back")
        assertNull(find("Copy link"))
        assertTrue(node("Terminal").config.getOrNull(SemanticsProperties.Disabled) != null)
        click("Files")
        assertEquals(listOf("copy", "files"), chosen)
        assertEquals(2, dismissed)
        click("Back")
        node("Copy link")
        click("Delete thread")
        assertEquals(listOf("copy", "files", "delete"), chosen)
    }

    private fun headerButtonStates() {
        host.show(darkTheme = false) {
            androidx.compose.foundation.layout.Row {
                GoatHeaderCircleButton(Icons.Rounded.Search, "Search", {}, selected = true)
                GoatHeaderCircleButton(Icons.Rounded.Delete, "Discard", {}, destructive = true)
            }
        }
        val search = node("Search")
        assertEquals(true, search.config.getOrNull(SemanticsProperties.Selected))
        assertEquals(Role.Button, search.config.getOrNull(SemanticsProperties.Role))
        assertEquals(null, node("Discard").config.getOrNull(SemanticsProperties.Selected))
        ComponentHost.writePng(host.renderContent(), File(outputDir, "a4-header-button-states.png"))
    }
}
