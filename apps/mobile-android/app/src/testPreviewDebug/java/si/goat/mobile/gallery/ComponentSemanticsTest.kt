package si.goat.mobile.gallery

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
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.components.GoatComposerSendButton

/** The composer button sends while there is something to send, and otherwise stops the run. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ComponentSemanticsTest {

    private val host = ComponentHost()

    @After
    fun tearDown() = host.close()

    private fun show(content: @Composable () -> Unit) = host.show(darkTheme = false, content = content)

    private fun SemanticsNode.role(): Role? = config.getOrNull(SemanticsProperties.Role)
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
        composerSendButtonSwitchesBetweenSendAndStop()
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
}
