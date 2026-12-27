package si.goat.mobile.ime

import android.app.Application
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.components.GoatFloatingDockLayout
import si.goat.mobile.designsystem.components.isKeyboardOverWindow
import si.goat.mobile.features.settings.bot.connectapps.TestScreen
import si.goat.mobile.navigation.LocalWorkspaceDockClearance
import si.goat.mobile.navigation.WorkspaceDockedContent

/**
 * P0-20: a workspace tab with a field and a button at its bottom (Inbox answers, search) keeps both above the keyboard. The
 * shell's own pieces: the floating dock layout and the panes WorkspaceShell puts in it.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w411dp-h891dp-xxhdpi")
class WorkspaceDockKeyboardTest {
    @Test
    fun theKeyboardLeavesATabsFieldAndButtonInSight() {
        var clearance = (-1).dp
        val screen = TestScreen {
            Box(Modifier.fillMaxSize().semantics { contentDescription = "Screen" }) {
                val keyboardUp = isKeyboardOverWindow()
                GoatFloatingDockLayout(dock = { BasicText("Dock", Modifier.height(56.dp)) }) { dockPadding ->
                    WorkspaceDockedContent(dockPadding = dockPadding, keyboardUp = keyboardUp) {
                        clearance = LocalWorkspaceDockClearance.current
                        Column(Modifier.fillMaxSize()) {
                            Spacer(Modifier.weight(1f))
                            BasicTextField("Reply", {}, Modifier.fillMaxWidth().height(48.dp).semantics { contentDescription = "Answer field" })
                            Button(onClick = {}, Modifier.semantics { contentDescription = "Submit" }) { Text("Submit") }
                        }
                    }
                }
            }
        }
        try {
            val bottom = screen.bounds("Screen").bottom
            assertTrue("the dock shows", screen.has("Dock"))
            assertTrue("lists clear the dock: $clearance", clearance >= 56.dp + 12.dp)
            screen.keyboard(300)
            val keyboardTop = bottom - 300f
            assertTrue("the dock hides for the keyboard", !screen.has("Dock"))
            val submit = screen.bounds("Submit").bottom
            val field = screen.bounds("Answer field").bottom
            assertTrue("Submit ends at ${submit}dp, the keyboard starts at ${keyboardTop}dp", submit <= keyboardTop + 0.5f)
            assertTrue("the field ends at ${field}dp, the keyboard starts at ${keyboardTop}dp", field <= keyboardTop + 0.5f)
            assertEquals("lists keep a small gap above the keyboard", 16.dp, clearance)
            screen.keyboard(0)
            assertTrue("the dock returns", screen.has("Dock"))
            assertTrue("the panes reach the bottom again: ${screen.bounds("Submit").bottom}", screen.bounds("Submit").bottom > keyboardTop + 200f)
        } finally {
            screen.close()
        }
    }
}
