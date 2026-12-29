package si.goat.mobile.crash

import android.app.Application
import android.content.res.Configuration
import android.graphics.Bitmap
import android.os.LocaleList
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.ClipboardManager
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.window.Dialog
import java.io.File
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.Beta33TouchScreen
import si.goat.mobile.designsystem.components.BoundedClipboard
import si.goat.mobile.designsystem.components.CLIPBOARD_MAX_BYTES
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.components.fitsClipboard
import si.goat.mobile.designsystem.components.requestFocusSafely
import si.goat.mobile.designsystem.components.requestFocusWhenShown
import si.goat.mobile.designsystem.components.uniqueListKeys
import si.goat.mobile.designsystem.l10n.firstLocale
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.mermaid.MermaidFlowDirection
import si.goat.mobile.features.richcontent.mermaid.MermaidLayout
import si.goat.mobile.features.richcontent.mermaid.MermaidThemePalette
import si.goat.mobile.features.richcontent.mermaid.renderMermaidThatFits

/** The shared guards against a crash, and that the screens use them. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class CrashGuardsTest {
    @Test
    fun aCopyIsMeasuredAsAndroidSendsIt() {
        assertEquals(256 * 1024, CLIPBOARD_MAX_BYTES)
        assertTrue(fitsClipboard("a".repeat(CLIPBOARD_MAX_BYTES), sdk = 34))
        assertFalse(fitsClipboard("a".repeat(CLIPBOARD_MAX_BYTES + 1), sdk = 34))
        for (text in listOf("é", "가", "😀", "a가😀é")) {
            val bytes = text.toByteArray().size
            assertTrue(text, fitsClipboard(text, bytes, sdk = 34))
            assertFalse(text, fitsClipboard(text, bytes - 1, sdk = 34))
        }
        // Before Android 11 every character takes two bytes.
        assertTrue(fitsClipboard("a".repeat(CLIPBOARD_MAX_BYTES / 2), sdk = 29))
        assertFalse(fitsClipboard("a".repeat(CLIPBOARD_MAX_BYTES / 2 + 1), sdk = 29))
    }

    /** Compose starts every dialog and sheet with Android's own clipboard again, so a guard around the whole app ends there. */
    @Test
    fun aSelectionInADialogCopiesToTheGuardedClipboard() {
        var inDialog: ClipboardManager? = null
        val screen = Beta33TouchScreen { Dialog({}) { GoatSelectionContainer { inDialog = LocalClipboardManager.current } } }
        try {
            assertTrue("$inDialog", inDialog is BoundedClipboard)
        } finally {
            screen.close()
        }
    }

    /** A new copy button must not bring the crash back. */
    @Test
    fun everyCopyInTheAppGoesThroughTheGuard() {
        val guard = "GuardedClipboard.kt"
        // They guard whole files, which have a limit of their own.
        val wholeFiles = setOf("ArtifactEditor.kt", "ArtifactsBrowser.kt", "FileSourceView.kt")
        val raw = Regex("""\bsetPrimaryClip\s*\(|\bLocalClipboardManager\.current|\bclipboard\w*\??\.setText\(|foundation\.text\.selection\.SelectionContainer$""")
        val sources = File("src/main/java").walk().filter { it.extension == "kt" && it.name != guard }.toList()
        assertTrue("sources not found", sources.size > 500)
        val found = sources.filter { it.name !in wholeFiles && it.name != "MessageSelection.kt" }
            .flatMap { file -> file.readLines().filter { raw.containsMatchIn(it) }.map { "${file.name}: ${it.trim()}" } }
        assertEquals(emptyList<String>(), found)
        for (name in wholeFiles) assertTrue(name, sources.single { it.name == name }.readText().contains("GuardedClipboard"))
    }

    @Test
    fun aFieldThatIsNotOnScreenDoesNotGetTheFocus() {
        assertThrows(IllegalStateException::class.java) { FocusRequester().requestFocus() }
        assertFalse(FocusRequester().requestFocusSafely())
        var hasFocus: Boolean? = null
        val screen = Beta33TouchScreen { LaunchedEffect(Unit) { hasFocus = FocusRequester().requestFocusWhenShown() } }
        try {
            assertEquals(false, hasFocus)
        } finally {
            screen.close()
        }
    }

    @Test
    fun entriesThatLookAlikeGetKeysOfTheirOwn() {
        assertEquals(listOf("a", "b", "a#2", "a#3"), listOf("a", "b", "a", "a").uniqueListKeys { it })
        val awkward = listOf("a", "a#2", "a").uniqueListKeys { it }
        assertEquals(awkward.distinct(), awkward)
    }

    @Test
    fun aConfigurationWithoutALanguage() {
        assertEquals(Locale.getDefault(), Configuration().apply { setLocales(LocaleList.getEmptyLocaleList()) }.firstLocale)
        assertEquals("ko", Configuration().apply { setLocale(Locale.KOREAN) }.firstLocale.language)
    }

    @Test
    fun aDiagramThatDoesNotFitTheMemoryGetsSmaller() {
        val layout = MermaidLayout.GraphLayout(100f, 100f, MermaidFlowDirection.entries.first(), emptyList(), emptyList())
        val theme = MermaidThemePalette.from(GoatTokens.LightColors)
        val tried = mutableListOf<Int>()
        val picture = renderMermaidThatFits(layout, theme, 3072) { _, _, side ->
            tried += side
            if (side > 1000) throw OutOfMemoryError()
            Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888)
        }
        assertEquals(listOf(3072, 1536, 768), tried)
        assertEquals(768, picture?.width)
        assertNull(renderMermaidThatFits(layout, theme, 3072) { _, _, _ -> throw OutOfMemoryError() })
    }
}
