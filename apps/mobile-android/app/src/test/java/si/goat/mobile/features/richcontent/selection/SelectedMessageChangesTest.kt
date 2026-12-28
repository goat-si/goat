package si.goat.mobile.features.richcontent.selection

import android.app.Application
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.Beta33NoMagnifier
import si.goat.mobile.Beta33TouchScreen

/** An answer that is still written may get shorter, or lose its row after a reconnect, while a finger selects its words. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi", shadows = [Beta33NoMagnifier::class])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SelectedMessageChangesTest {
    private val long = "The words of a long answer that a person reads and selects while it is written.\nSecond line of it with more words.\nThird."
    private var rows by mutableStateOf(listOf("a" to long, "b" to "Another message below it."))

    private fun whileSelecting(change: Beta33TouchScreen.() -> Unit) {
        var crash: Throwable? = null
        val before = Thread.currentThread().uncaughtExceptionHandler
        Thread.currentThread().setUncaughtExceptionHandler { _, error -> crash = crash ?: error }
        val screen = Beta33TouchScreen {
            LazyColumn(Modifier.fillMaxSize()) {
                items(rows, key = { it.first }) { (_, body) -> MessageSelectionContainer { BasicText(body) } }
            }
        }
        try {
            val end = screen.placeOf("Third")
            screen.down(end)
            screen.hold()
            assertTrue("The words are selected: ${MessageSelectionFocus.isHeld}", MessageSelectionFocus.isHeld)
            screen.moveTo(end - Offset(0f, 30f), steps = 2)
            screen.change()
            screen.moveTo(end + Offset(60f, 40f), steps = 4)
            screen.moveTo(Offset(4f, 4f), steps = 4)
            screen.up()
            screen.settle(30)
            assertNull("The change ended the app: ${crash?.stackTraceToString()?.take(1_500)}", crash)
            assertEquals(rows.map { it.second }.filter { it.isNotEmpty() }, screen.texts().filter { it.isNotEmpty() })
        } finally {
            screen.close()
            Thread.currentThread().uncaughtExceptionHandler = before
        }
    }

    @Test
    fun theTextGetsShorter() = whileSelecting { rows = listOf("a" to "The", rows[1]); settle(2) }

    @Test
    fun theTextIsEmptyForAMoment() = whileSelecting {
        rows = listOf("a" to "", rows[1]); settle(1)
        moveTo(Offset(100f, 100f), steps = 2)
        rows = listOf("a" to long, rows[1]); settle(1)
    }

    @Test
    fun theRowGoesAway() = whileSelecting { rows = rows.drop(1); settle(2) }

    @Test
    fun everyRowGoesAwayAndComesBack() = whileSelecting {
        val all = rows
        rows = emptyList(); settle(1)
        moveTo(Offset(100f, 100f), steps = 2)
        rows = all; settle(1)
    }

    /** The change and the finger arrive in the same frame, before anything is laid out again. */
    @Test
    fun theTextGetsShorterInTheFrameOfAMove() = whileSelecting { rows = listOf("a" to "The", rows[1]) }
}
