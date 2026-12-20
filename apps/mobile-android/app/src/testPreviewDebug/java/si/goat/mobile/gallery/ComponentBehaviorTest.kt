package si.goat.mobile.gallery

import android.text.InputType
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Inbox
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.unit.dp
import androidx.core.graphics.Insets
import androidx.core.view.WindowInsetsCompat
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.components.GoatAccountAvatarButton
import si.goat.mobile.designsystem.components.GoatCapsuleDock
import si.goat.mobile.designsystem.components.GoatChip
import si.goat.mobile.designsystem.components.GoatComposerAttachButton
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.components.GoatComposerFieldText
import si.goat.mobile.designsystem.components.GoatComposerSendButton
import si.goat.mobile.designsystem.components.GoatEmptyState
import si.goat.mobile.designsystem.components.GoatErrorState
import si.goat.mobile.designsystem.components.GoatFilterPill
import si.goat.mobile.designsystem.components.GoatFloatingDockLayout
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatHeaderTitle
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.components.GoatSwitch
import si.goat.mobile.designsystem.components.GoatSwitchRow
import si.goat.mobile.designsystem.components.GoatTabHeader
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatLayout

/**
 * Layout under constraint and the newer shared pieces: equal-slot controls keep 48dp at narrow
 * widths, the composer keeps room for the editor and its rail under tight width and height, and the
 * inputs, switches and state views expose the right TalkBack semantics. One test method for the
 * same Robolectric reason as [ComponentSemanticsTest].
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ComponentBehaviorTest {

    private val host = ComponentHost()

    @After
    fun tearDown() = host.close()

    private fun show(content: @Composable () -> Unit) = host.show(darkTheme = true, content = content)

    private fun SemanticsNode.labels(): List<String> =
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    private fun SemanticsNode.widthDp(): Float = boundsInRoot.width / host.density
    // Laid-out width: a slot scrolled partly out of view still has its full touch target.
    private fun SemanticsNode.layoutWidthDp(): Float = size.width / host.density
    private fun SemanticsNode.heightDp(): Float = boundsInRoot.height / host.density
    private fun SemanticsNode.bottomDp(): Float = boundsInRoot.bottom / host.density
    private fun SemanticsNode.click() {
        assertTrue("click not handled", config[SemanticsActions.OnClick].action!!.invoke())
        host.settle(200)
    }

    private fun node(label: String): SemanticsNode =
        host.nodes().firstOrNull { n -> n.labels().any { it == label } }
            ?: throw AssertionError("no node '$label' in ${host.nodes().map { it.labels() }}")

    @Test
    fun constrainedLayoutsAndNewerPiecesBehave() {
        segmentedControlAndDockKeepTouchTargetsWhenNarrow()
        compactComposerKeepsRoomForTheEditor()
        expandedComposerKeepsItsRailInsideABoundedHeight()
        dockAnnouncesTheAttentionDot()
        textFieldsExposeErrorAndPassword()
        switchesAreSwitchesAndToggle()
        stateViewsHaveHeadingsAndActions()
        errorStateWrapsItsActionsWhenNarrow()
        floatingDockLayoutHidesForTheKeyboardAndPadsForIt()
        floatingDockLayoutCountsAncestorConsumptionOnce()
        parityPassFiveRows()
    }

    private fun segmentedControlAndDockKeepTouchTargetsWhenNarrow() {
        show {
            Box(Modifier.width(200.dp)) {
                GoatSegmentedControl(listOf("Files", "Memory", "Notes", "Media", "Usage"), selectedIndex = 0, onSelect = {})
            }
        }
        val segments = host.nodes().filter { it.config.getOrNull(SemanticsProperties.Role) == Role.Tab }
        assertEquals(5, segments.size)
        segments.forEach { assertTrue("segment ${it.labels()} is ${it.layoutWidthDp()}dp", it.layoutWidthDp() >= 47.5f) }
        show { Box(Modifier.width(150.dp)) { GoatCapsuleDock(items = dockItems(), selectedKey = "bots", onSelect = {}) } }
        val tabs = host.nodes().filter { it.config.getOrNull(SemanticsProperties.Role) == Role.Tab }
        assertEquals(4, tabs.size)
        tabs.forEach { assertTrue("dock tab ${it.labels()} is ${it.layoutWidthDp()}dp", it.layoutWidthDp() >= 47.5f) }
    }

    private fun compactComposerKeepsRoomForTheEditor() {
        show {
            Box(Modifier.width(240.dp)) {
                GoatComposerCapsule(
                    leading = { GoatComposerAttachButton(onClick = {}) },
                    field = { GoatComposerFieldText(value = "", onValueChange = {}, placeholder = "Message") },
                    rail = { GoatChip(label = "Claude Opus 5.5 · Extra high reasoning · Full access", onClick = {}) },
                    action = { GoatComposerSendButton(canSend = false, isRunning = false, onSend = {}, onStop = {}) },
                )
            }
        }
        val field = node("Message")
        assertTrue("editor is ${field.widthDp()}dp wide", field.widthDp() >= 79.5f)
        val send = node("Send message")
        assertTrue("send is ${send.widthDp()}dp wide", send.widthDp() >= 47.5f && send.heightDp() >= 47.5f)
        val chip = host.nodes().first { n -> n.labels().any { it.startsWith("Claude Opus") } }
        assertTrue("model chip is ${chip.widthDp()}dp wide", chip.widthDp() >= 47.5f)
        assertTrue("chip ends before send", chip.boundsInRoot.right <= send.boundsInRoot.left + 0.5f)
    }

    private fun expandedComposerKeepsItsRailInsideABoundedHeight() {
        val longDraft = (1..12).joinToString("\n") { "Line $it of a long draft" }
        show {
            Box(Modifier.width(320.dp).height(200.dp)) {
                GoatComposerCapsule(
                    expanded = true,
                    leading = { GoatComposerAttachButton(onClick = {}) },
                    field = { GoatComposerFieldText(value = longDraft, onValueChange = {}, placeholder = "Message") },
                    action = { GoatComposerSendButton(canSend = true, isRunning = false, onSend = {}, onStop = {}) },
                    // Staged attachments taller than the space left: they must not push the rail out.
                    accessory = { Box(Modifier.fillMaxWidth().height(180.dp)) { Text("Staged photos") } },
                )
            }
        }
        val send = node("Send message")
        val attach = node("Add attachment")
        assertTrue("send bottom ${send.bottomDp()}dp is inside 200dp", send.bottomDp() <= 200.5f)
        assertTrue("attach bottom ${attach.bottomDp()}dp is inside 200dp", attach.bottomDp() <= 200.5f)
        assertTrue(send.heightDp() >= 47.5f)
        assertTrue(attach.heightDp() >= 47.5f)
        assertTrue("editor keeps a visible line", node("Message").heightDp() >= 20f)
    }

    private fun errorStateWrapsItsActionsWhenNarrow() {
        show {
            Box(Modifier.width(200.dp)) {
                GoatErrorState(
                    title = "Could not load",
                    message = "Try again.",
                    onRetry = {},
                    retryLabel = "Try again now",
                    secondaryLabel = "Open host settings",
                    onSecondary = {},
                )
            }
        }
        listOf("Try again now", "Open host settings").forEach { label ->
            val button = node(label)
            assertTrue("$label is ${button.widthDp()}dp wide", button.widthDp() >= 47.5f && button.heightDp() >= 47.5f)
        }
    }

    private fun floatingDockLayoutCountsAncestorConsumptionOnce() {
        val navigationOnly = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, 96))
            .build()
        // An ancestor already took 24dp of the 48dp navigation bar: the dock pads the other 24dp.
        show {
            Box(
                Modifier.fillMaxWidth().height(400.dp)
                    .semantics { contentDescription = "Container" }
                    .consumeWindowInsets(PaddingValues(bottom = 24.dp)),
            ) {
                GoatFloatingDockLayout(dock = { GoatCapsuleDock(items = dockItems(), selectedKey = "bots", onSelect = {}) }) {
                    Text("Row")
                }
            }
        }
        host.dispatchInsets(navigationOnly)
        val containerBottom = node("Container").boundsInRoot.bottom / host.density
        val tabBottom = node("Bots").boundsInRoot.bottom / host.density
        // 24dp remaining inset + 6dp dock inset + 7dp dock padding below the tab row.
        val gap = containerBottom - tabBottom
        assertTrue("dock sits ${gap}dp above the bottom, expected 37dp", gap in 36f..38f)
        // An ancestor that applied imePadding() consumed the keyboard; the dock still hides for it.
        show {
            Box(Modifier.fillMaxWidth().height(400.dp).consumeWindowInsets(WindowInsets.ime)) {
                GoatFloatingDockLayout(dock = { GoatCapsuleDock(items = dockItems(), selectedKey = "bots", onSelect = {}) }) {
                    Text("Row")
                }
            }
        }
        host.dispatchInsets(
            WindowInsetsCompat.Builder()
                .setInsets(WindowInsetsCompat.Type.ime(), Insets.of(0, 0, 0, 600))
                .setVisible(WindowInsetsCompat.Type.ime(), true)
                .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, 96))
                .build(),
        )
        assertTrue("dock hides under an ancestor's imePadding", host.nodes().none { n -> n.labels().contains("Bots") })
        host.dispatchInsets(navigationOnly)
    }

    private fun floatingDockLayoutHidesForTheKeyboardAndPadsForIt() {
        var bottomPadding = -1f
        show {
            Box(Modifier.fillMaxWidth().height(400.dp)) {
                GoatFloatingDockLayout(dock = { GoatCapsuleDock(items = dockItems(), selectedKey = "bots", onSelect = {}) }) { padding ->
                    bottomPadding = padding.calculateBottomPadding().value
                    Text("Row")
                }
            }
        }
        assertTrue("dock shows", host.nodes().any { n -> n.labels().contains("Bots") })
        assertTrue("content clears the dock: $bottomPadding", bottomPadding >= 48f)
        // Keyboard up (300dp at xhdpi) over a 48dp navigation bar.
        host.dispatchInsets(
            WindowInsetsCompat.Builder()
                .setInsets(WindowInsetsCompat.Type.ime(), Insets.of(0, 0, 0, 600))
                .setVisible(WindowInsetsCompat.Type.ime(), true)
                .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, 96))
                .build(),
        )
        assertTrue("dock hides for the keyboard", host.nodes().none { n -> n.labels().contains("Bots") })
        assertEquals("content pads for the keyboard", 300f, bottomPadding, 0.5f)
        host.dispatchInsets(
            WindowInsetsCompat.Builder()
                .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, 96))
                .build(),
        )
        assertTrue("dock returns", host.nodes().any { n -> n.labels().contains("Bots") })
    }

    private fun dockAnnouncesTheAttentionDot() {
        show { GoatCapsuleDock(items = dockItems(), selectedKey = "bots", onSelect = {}) }
        assertEquals("Needs attention", node("Inbox, 3 waiting").config.getOrNull(SemanticsProperties.StateDescription))
        assertEquals(null, node("Bots").config.getOrNull(SemanticsProperties.StateDescription))
    }

    private fun textFieldsExposeErrorAndPassword() {
        var text by mutableStateOf("")
        show {
            GoatTextField(value = text, onValueChange = { text = it }, placeholder = "Branch name", errorMessage = "Branch exists")
            GoatTextField(value = "secret", onValueChange = {}, placeholder = "Passphrase", secure = true)
        }
        val branch = node("Branch name")
        assertEquals("Branch exists", branch.config.getOrNull(SemanticsProperties.Error))
        assertTrue(branch.heightDp() >= 47.5f)
        branch.config[SemanticsActions.SetText].action!!.invoke(androidx.compose.ui.text.AnnotatedString("dev"))
        host.settle(200)
        assertEquals("dev", text)
        val passphrase = node("Passphrase")
        assertNotNull(passphrase.config.getOrNull(SemanticsProperties.Password))
        // The keyboard the system would open: a password variation with no autocorrect.
        passphrase.config[SemanticsActions.RequestFocus].action!!.invoke()
        host.settle(200)
        val info = assertNotNull_(host.focusedEditorInfo(), "secure field opened no input connection")
        assertEquals(
            InputType.TYPE_TEXT_VARIATION_PASSWORD,
            info.inputType and InputType.TYPE_MASK_VARIATION,
        )
        assertEquals(0, info.inputType and InputType.TYPE_TEXT_FLAG_AUTO_CORRECT)
    }

    private fun <T> assertNotNull_(value: T?, message: String): T = value ?: throw AssertionError(message)

    private fun switchesAreSwitchesAndToggle() {
        var amend by mutableStateOf(false)
        var notify by mutableStateOf(true)
        show {
            GoatSwitch(checked = amend, onCheckedChange = { amend = it }, contentDescription = "Amend")
            GoatSwitchRow(title = "Finished runs", checked = notify, onCheckedChange = { notify = it })
        }
        val switch = node("Amend")
        assertEquals(Role.Switch, switch.config.getOrNull(SemanticsProperties.Role))
        assertEquals(ToggleableState.Off, switch.config.getOrNull(SemanticsProperties.ToggleableState))
        assertTrue(switch.widthDp() >= 47.5f && switch.heightDp() >= 47.5f)
        switch.click()
        assertEquals(true, amend)
        assertEquals(ToggleableState.On, node("Amend").config.getOrNull(SemanticsProperties.ToggleableState))
        val row = node("Finished runs")
        assertEquals(Role.Switch, row.config.getOrNull(SemanticsProperties.Role))
        assertEquals(ToggleableState.On, row.config.getOrNull(SemanticsProperties.ToggleableState))
        row.click()
        assertEquals(false, notify)
        // The row is one switch: its inner track adds no second toggle node.
        assertEquals(2, host.nodes().count { it.config.getOrNull(SemanticsProperties.Role) == Role.Switch })
    }

    /** Coordinator parity pass 5, rows N6-108 to N6-113 (shared component look and states). */
    private fun parityPassFiveRows() {
        // N6-108: state card actions wrap instead of squeezing at narrow width.
        show {
            Box(Modifier.width(220.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Inbox,
                    headline = "No machines",
                    detail = "Pair a machine to start.",
                    primaryLabel = "Pair a machine",
                    onPrimaryClick = {},
                    secondaryLabel = "Retry connection",
                    onSecondaryClick = {},
                )
            }
        }
        listOf("Pair a machine", "Retry connection").forEach { label ->
            val button = node(label)
            assertTrue("$label is ${button.widthDp()}dp wide", button.widthDp() >= 47.5f && button.heightDp() >= 47.5f)
        }
        // N6-111: a disabled filter pill is disabled for TalkBack and does not act.
        var pillClicks = 0
        show { GoatFilterPill(label = "Done", selected = false, onClick = { pillClicks++ }, enabled = false) }
        assertNotNull(node("Done").config.getOrNull(SemanticsProperties.Disabled))
        // N6-113: a static chip announces no selection state; an actionable one does.
        show {
            androidx.compose.foundation.layout.Column {
                GoatChip(label = "Static")
                GoatChip(label = "Actionable", onClick = {})
            }
        }
        assertEquals(null, node("Static").config.getOrNull(SemanticsProperties.Selected))
        assertEquals(false, node("Actionable").config.getOrNull(SemanticsProperties.Selected))
        // N6-113: header circles sit with their visible edge 16dp from the screen edge (iOS).
        show {
            GoatTabHeader(
                leading = { GoatAccountAvatarButton("JK", "Account", {}) },
                trailing = { GoatHeaderCircleButton(Icons.Rounded.Inbox, "Inbox", {}) },
                windowInsets = WindowInsets(0, 0, 0, 0),
            ) { GoatHeaderTitle("Threads") }
        }
        val circleInset = (GoatLayout.MinTouchTarget.value - GoatLayout.HeaderActionButtonSize.value) / 2
        val avatarLeft = node("Account").boundsInRoot.left / host.density + circleInset
        assertEquals("avatar circle edge", 16f, avatarLeft, 0.6f)
        // N6-110: a disabled switch row is disabled for TalkBack as a whole.
        show { GoatSwitchRow(title = "Locked", checked = true, onCheckedChange = {}, enabled = false) }
        assertNotNull(node("Locked").config.getOrNull(SemanticsProperties.Disabled))
    }

    private fun stateViewsHaveHeadingsAndActions() {
        var retried = 0
        var acted = 0
        show {
            GoatErrorState(title = "Could not load", message = "Try again.", onRetry = { retried++ })
            GoatEmptyState(
                icon = Icons.Rounded.Inbox,
                title = "Nothing needs you",
                subtitle = "All clear.",
                actionLabel = "Open threads",
                onAction = { acted++ },
            )
        }
        assertNotNull(node("Could not load").config.getOrNull(SemanticsProperties.Heading))
        assertNotNull(node("Nothing needs you").config.getOrNull(SemanticsProperties.Heading))
        node("Retry").click()
        node("Open threads").click()
        assertEquals(1, retried)
        assertEquals(1, acted)
    }
}
