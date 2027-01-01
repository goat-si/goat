package si.goat.mobile.designsystem.components

import androidx.compose.runtime.Composable
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.devtools.files.GoToLineDialog
import si.goat.mobile.features.threads.list.RenameThreadDialog
import si.goat.mobile.testsupport.ThemedScreen

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en-w411dp-h891dp")
class GoatDialogFieldTest {
    private class Screen(content: @Composable () -> Unit) : ThemedScreen(content) {
        fun field() = nodes().single { SemanticsActions.SetText in it.config }.config
        fun write(text: String) { field()[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text)); settle() }
        fun done() { field()[SemanticsActions.OnImeAction].action!!.invoke(); settle() }
    }

    private var screen: Screen? = null
    private fun open(content: @Composable () -> Unit) = Screen(content).also { screen = it }

    @After fun tearDown() { screen?.close() }

    @Test fun aRenameStartsAfterTheOldTitleAndDoneRenames() {
        val renamed = mutableListOf<String>()
        val ui = open { RenameThreadDialog("Lantern", null, onDismiss = {}, onConfirm = { renamed += it }) }
        assertEquals(true, ui.field().getOrNull(SemanticsProperties.Focused))
        assertEquals(TextRange(7), ui.field()[SemanticsProperties.TextSelectionRange])
        ui.write(" ")
        ui.done()
        assertEquals(emptyList<String>(), renamed)
        ui.write("Lighthouse")
        ui.done()
        assertEquals(listOf("Lighthouse"), renamed)
    }

    @Test fun aLineNumberTakesDigitsAndDoneWaitsForOne() {
        val lines = mutableListOf<Int>()
        val ui = open { GoToLineDialog(onGo = { lines += it }, onDismiss = {}) }
        ui.done()
        assertEquals(emptyList<Int>(), lines)
        ui.write("4a2")
        assertEquals("42", ui.field()[SemanticsProperties.EditableText].text)
        ui.done()
        assertEquals(listOf(42), lines)
    }
}
