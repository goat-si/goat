package si.goat.mobile.gallery

import android.text.InputType
import androidx.compose.foundation.layout.height
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.components.GoatTextField

/** A secure text field is a password for accessibility and for the keyboard, and a text field exposes its error. */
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
    private fun SemanticsNode.heightDp(): Float = boundsInRoot.height / host.density

    private fun node(label: String): SemanticsNode =
        host.nodes().firstOrNull { n -> n.labels().any { it == label } }
            ?: throw AssertionError("no node '$label' in ${host.nodes().map { it.labels() }}")

    @Test
    fun constrainedLayoutsAndNewerPiecesBehave() {
        textFieldsExposeErrorAndPassword()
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
}
