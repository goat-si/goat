package si.goat.mobile.gallery

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.components.GoatAccountAvatarButton
import si.goat.mobile.designsystem.components.GoatCapsuleDock
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatChip
import si.goat.mobile.designsystem.components.GoatComposerAttachButton
import si.goat.mobile.designsystem.components.GoatComposerSendButton
import si.goat.mobile.designsystem.components.GoatDockComposer
import si.goat.mobile.designsystem.components.GoatFilterPill
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatHeaderTitle
import si.goat.mobile.designsystem.components.GoatIconButton
import si.goat.mobile.designsystem.components.GoatListRow
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.designsystem.components.GoatSheetSurface
import si.goat.mobile.designsystem.components.GoatTabHeader

/**
 * TalkBack semantics and touch targets of the shared look components: role, selected state,
 * labels, disabled state, heading, and the 48dp minimum on every clickable node.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ComponentSemanticsTest {

    private val host = ComponentHost()

    @After
    fun tearDown() = host.close()

    private fun show(content: @Composable () -> Unit) = host.show(darkTheme = false, content = content)

    private fun SemanticsNode.role(): Role? = config.getOrNull(SemanticsProperties.Role)
    private fun SemanticsNode.selected(): Boolean? = config.getOrNull(SemanticsProperties.Selected)
    private fun SemanticsNode.disabled(): Boolean = config.getOrNull(SemanticsProperties.Disabled) != null
    private fun SemanticsNode.labels(): List<String> =
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    private fun SemanticsNode.click() {
        assertTrue("click not handled", config[SemanticsActions.OnClick].action!!.invoke())
        host.settle(200)
    }
    private fun SemanticsNode.widthDp(): Float = boundsInRoot.width / host.density
    private fun SemanticsNode.heightDp(): Float = boundsInRoot.height / host.density

    private fun clickables(): List<SemanticsNode> =
        host.nodes().filter { it.config.getOrNull(SemanticsActions.OnClick) != null }

    private fun node(label: String): SemanticsNode =
        host.nodes().firstOrNull { n -> n.labels().any { it == label } }
            ?: throw AssertionError("no node '$label' in ${host.nodes().map { it.labels() }}")

    private fun assertTouchTarget(node: SemanticsNode, label: String) {
        assertTrue("$label is ${node.widthDp()}dp wide", node.widthDp() >= 47.5f)
        assertTrue("$label is ${node.heightDp()}dp high", node.heightDp() >= 47.5f)
    }

    /**
     * One test method: Compose's main dispatcher is bound to the first test's Choreographer, which
     * Robolectric resets between methods, so a second method would never recompose (the same reason
     * the contact sheet tests run one scenario list per class in their own JVM).
     */
    @Test
    fun sharedComponentsExposeTalkBackSemanticsAndTouchTargets() {
        dockTabsAreSelectableTabsWithLabelsAndTouchTargets()
        dockShowsNoSelectionWhileSettingsIsOpen()
        headerButtonsAreLabelledButtonsAndTheTitleIsAHeading()
        segmentedControlExposesSelectedTabsAndSelects()
        chipsAndFilterPillsCarrySelectionAndDisabledState()
        buttonsAreButtonsWithTouchTargetsAndDisabledState()
        listRowsAndCardsExposeSelectionAndClicks()
        composerSendButtonSwitchesBetweenSendAndStop()
        composerAttachButtonIsALabelledButton()
        sheetSurfaceHasAHeadingAndALabelledCloseButtonAndHidesTheGrabber()
        searchFieldIsEditableAndOffersAClearButtonOnlyWithAQuery()
        everyClickableInTheGalleryMeetsTheTouchFloor()
    }

    private fun dockTabsAreSelectableTabsWithLabelsAndTouchTargets() {
        var picked: String? = null
        var composerClicks = 0
        show {
            GoatCapsuleDock(
                items = dockItems(),
                selectedKey = "threads",
                onSelect = { picked = it.key },
                composer = GoatDockComposer("New thread") { composerClicks++ },
            )
        }
        val tabs = host.nodes().filter { it.role() == Role.Tab }
        assertEquals(4, tabs.size)
        assertEquals(listOf(false, true, false, false), tabs.sortedBy { it.boundsInRoot.left }.map { it.selected() })
        tabs.forEach { assertTouchTarget(it, "dock tab ${it.labels()}") }
        assertTrue(node("Inbox, 3 waiting").role() == Role.Tab)
        node("Inbox, 3 waiting").click()
        assertEquals("inbox", picked)
        val composer = node("New thread")
        assertEquals(Role.Button, composer.role())
        assertTouchTarget(composer, "dock composer")
        composer.click()
        assertEquals(1, composerClicks)
        val groups = host.nodes(merged = false).filter { it.config.getOrNull(SemanticsProperties.SelectableGroup) != null }
        assertEquals("one selectable group holds the tabs", 1, groups.size)
    }

    private fun dockShowsNoSelectionWhileSettingsIsOpen() {
        show { GoatCapsuleDock(items = dockItems(), selectedKey = null, onSelect = {}) }
        val tabs = host.nodes().filter { it.role() == Role.Tab }
        assertEquals(4, tabs.size)
        assertTrue(tabs.none { it.selected() == true })
    }

    private fun headerButtonsAreLabelledButtonsAndTheTitleIsAHeading() {
        var account = 0
        var trailing = 0
        show {
            GoatTabHeader(
                leading = { GoatAccountAvatarButton("JK", "Account and connections", { account++ }) },
                trailing = { GoatHeaderCircleButton(Icons.Rounded.Search, "Filter threads", { trailing++ }) },
                windowInsets = androidx.compose.foundation.layout.WindowInsets(0, 0, 0, 0),
            ) { GoatHeaderTitle("Threads") }
        }
        val avatar = node("Account and connections")
        assertEquals(Role.Button, avatar.role())
        assertTouchTarget(avatar, "account button")
        avatar.click()
        assertEquals(1, account)
        val search = node("Filter threads")
        assertEquals(Role.Button, search.role())
        assertTouchTarget(search, "header circle button")
        search.click()
        assertEquals(1, trailing)
        assertNotNull(node("Threads").config.getOrNull(SemanticsProperties.Heading))
        val headerHeight = host.contentHeightDp
        assertTrue("header row is 52dp, was $headerHeight", headerHeight in 51.5f..52.5f)
    }

    private fun segmentedControlExposesSelectedTabsAndSelects() {
        var selected = -1
        show { GoatSegmentedControl(listOf("Files", "Memory", "Artifacts"), selectedIndex = 1, onSelect = { selected = it }) }
        val segments = host.nodes().filter { it.role() == Role.Tab }.sortedBy { it.boundsInRoot.left }
        assertEquals(listOf("Files", "Memory", "Artifacts"), segments.map { it.labels().first() })
        assertEquals(listOf(false, true, false), segments.map { it.selected() })
        segments.forEach { assertTouchTarget(it, "segment ${it.labels()}") }
        segments[2].click()
        assertEquals(2, selected)
    }

    private fun chipsAndFilterPillsCarrySelectionAndDisabledState() {
        show {
            androidx.compose.foundation.layout.Column {
                GoatChip(label = "All", selected = true, onClick = {})
                GoatChip(label = "Off", enabled = false, onClick = {})
                GoatFilterPill(label = "Needs you", selected = true, onClick = {}, count = 3)
            }
        }
        val all = node("All")
        assertEquals(true, all.selected())
        assertTouchTarget(all, "chip")
        assertTrue("disabled chip is marked disabled", node("Off").disabled())
        val pill = host.nodes().first { n -> n.labels().any { it.startsWith("Needs you") } }
        assertEquals(Role.Tab, pill.role())
        assertEquals(true, pill.selected())
        assertTouchTarget(pill, "filter pill")
    }

    private fun buttonsAreButtonsWithTouchTargetsAndDisabledState() {
        var primary = 0
        show {
            androidx.compose.foundation.layout.Column {
                GoatPrimaryButton(text = "Approve", onClick = { primary++ })
                GoatSecondaryButton(text = "Later", enabled = false, onClick = {})
                GoatIconButton(Icons.Rounded.Add, "Add attachment", {})
            }
        }
        val approve = node("Approve")
        assertEquals(Role.Button, approve.role())
        assertTouchTarget(approve, "primary button")
        approve.click()
        assertEquals(1, primary)
        assertTrue(node("Later").disabled())
        val icon = node("Add attachment")
        assertEquals(Role.Button, icon.role())
        assertTouchTarget(icon, "icon button")
    }

    private fun listRowsAndCardsExposeSelectionAndClicks() {
        var cardClicks = 0
        show {
            androidx.compose.foundation.layout.Column {
                GoatListRow(title = "System", selected = true, onClick = {})
                GoatListRow(title = "Light", onClick = {})
                GoatCard(onClick = { cardClicks++ }, onClickLabel = "Open card") { Text("Card body") }
            }
        }
        assertEquals(true, node("System").selected())
        assertFalse(node("Light").selected() == true)
        assertTrue(node("System").heightDp() >= 47.5f)
        val card = node("Card body")
        assertEquals(Role.Button, card.role())
        card.click()
        assertEquals(1, cardClicks)
    }

    private fun composerAttachButtonIsALabelledButton() {
        var attached = 0
        show { GoatComposerAttachButton(onClick = { attached++ }) }
        val attach = node("Add attachment")
        assertEquals(Role.Button, attach.role())
        assertTouchTarget(attach, "attach button")
        attach.click()
        assertEquals(1, attached)
    }

    private fun composerSendButtonSwitchesBetweenSendAndStop() {
        var sent = 0
        var stopped = 0
        var running by mutableStateOf(false)
        var canSend by mutableStateOf(false)
        show { GoatComposerSendButton(canSend = canSend, isRunning = running, onSend = { sent++ }, onStop = { stopped++ }) }
        val idle = node("Send message")
        assertEquals(Role.Button, idle.role())
        assertTouchTarget(idle, "send button")
        assertTrue("send is disabled without text", idle.disabled())
        canSend = true
        host.settle(200)
        node("Send message").click()
        assertEquals(1, sent)
        // A sendable draft still sends while a run streams (iOS ThreadComposerComponents.swift:556).
        running = true
        host.settle(200)
        assertNull(host.nodes().firstOrNull { n -> n.labels().contains("Stop run") })
        node("Send message").click()
        assertEquals(2, sent)
        canSend = false
        host.settle(200)
        node("Stop run").click()
        assertEquals(1, stopped)
    }

    private fun sheetSurfaceHasAHeadingAndALabelledCloseButtonAndHidesTheGrabber() {
        var closed = 0
        show { GoatSheetSurface(title = "Choose model", onClose = { closed++ }) { Text("Row") } }
        assertNotNull(node("Choose model").config.getOrNull(SemanticsProperties.Heading))
        val close = node("Close")
        assertEquals(Role.Button, close.role())
        assertTouchTarget(close, "sheet close")
        close.click()
        assertEquals(1, closed)
        // Only the title, the row text and the close button are announced; the grabber is decorative.
        val announced = host.nodes().filter { it.labels().isNotEmpty() }.flatMap { it.labels() }.toSet()
        assertEquals(setOf("Choose model", "Close", "Row"), announced)
    }

    private fun searchFieldIsEditableAndOffersAClearButtonOnlyWithAQuery() {
        var query by mutableStateOf("")
        show { GoatSearchField(query = query, placeholder = "Filter files", onQueryChange = { query = it }) }
        val field = host.nodes().first { it.config.getOrNull(SemanticsActions.SetText) != null }
        assertTrue(field.heightDp() >= 47.5f)
        assertNull(host.nodes().firstOrNull { n -> n.labels().contains("Clear search") })
        field.config[SemanticsActions.SetText].action!!.invoke(androidx.compose.ui.text.AnnotatedString("abc"))
        host.settle(200)
        assertEquals("abc", query)
        val clear = node("Clear search")
        assertTouchTarget(clear, "clear search")
        clear.click()
        assertEquals("", query)
    }

    private fun everyClickableInTheGalleryMeetsTheTouchFloor() {
        gallerySections.forEach { section ->
            show { section.content() }
            clickables().forEach { node ->
                // Laid-out size: a slot scrolled partly out of view keeps its full touch target.
                val width = node.size.width / host.density
                val height = node.size.height / host.density
                assertTrue(
                    "${section.name}: '${node.labels()}' is ${width}x${height}dp",
                    width >= 47.5f && height >= 47.5f,
                )
            }
        }
    }
}
