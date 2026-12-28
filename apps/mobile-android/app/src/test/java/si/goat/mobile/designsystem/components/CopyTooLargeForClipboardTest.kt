package si.goat.mobile.designsystem.components

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.os.TransactionTooLargeException
import androidx.compose.runtime.Composable
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowClipboardManager
import org.robolectric.shadows.ShadowToast
import si.goat.mobile.Beta33NoMagnifier
import si.goat.mobile.Beta33TouchScreen
import si.goat.mobile.features.artifacts.ArtifactSourceText
import si.goat.mobile.features.artifacts.GoneArtifactText
import si.goat.mobile.features.devtools.FilePreviewMetaItem
import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.devtools.files.FileSourceMenu
import si.goat.mobile.features.devtools.files.WorkspaceFileText
import si.goat.mobile.features.devtools.files.copyableText

/**
 * The clipboard of a phone: Android hands the text to another process as UTF-8 (TextUtils.writeToParcel) and throws when it does not
 * fit the buffer of one transaction, which is 1 MB less two pages.
 */
@Implements(ClipboardManager::class)
class ClipboardWithLimit : ShadowClipboardManager() {
    @Implementation
    override fun setPrimaryClip(clip: ClipData) {
        val bytes = clip.getItemAt(0).text.toString().toByteArray().size
        if (bytes >= 1024 * 1024 - 8 * 1024) throw RuntimeException(TransactionTooLargeException("data parcel size $bytes bytes"))
        super.setPrimaryClip(clip)
    }
}

/** Copy on a text of up to 1 MB (ARTIFACT_MAX_TEXT_BYTES) must not end the app. */
@RunWith(RobolectricTestRunner::class)
@Config(
    sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi",
    shadows = [Beta33NoMagnifier::class, ClipboardWithLimit::class],
)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class CopyTooLargeForClipboardTest {
    /** 1 MB as UTF-8, the most a host keeps in an artifact and sends of a file, in 349,500 characters. */
    private val large = ("가".repeat(499) + "\n").repeat(699).also { check(it.toByteArray().size in 1_040_384..1_048_576) }

    @Test
    fun theTextOfAGoneArtifact() {
        val screen = Beta33TouchScreen { GoneArtifactText(large, onDiscard = {}) }
        try {
            screen.click("Copy")
            assertTrue(screen.has("Copy"))
            assertEquals("Could not copy text.", ShadowToast.getTextOfLatestToast())
        } finally {
            screen.close()
        }
    }

    private fun copyBySelection(word: String, content: @Composable () -> Unit) {
        val screen = Beta33TouchScreen(content = content)
        try {
            screen.longPress(screen.placeOf(word))
            screen.toolbarClick("Select all")
            screen.toolbarClick("Copy")
        } finally {
            screen.close()
        }
    }

    @Test
    fun theSelectedTextOfAGoneArtifact() {
        copyBySelection("가") { GoneArtifactText(large, onDiscard = {}) }
        assertEquals("Could not copy text.", ShadowToast.getTextOfLatestToast())
    }

    @Test
    fun theSelectedSourceOfAnArtifact() {
        copyBySelection("가") { ArtifactSourceText(large, kind = "text", title = "notes.txt") }
        assertEquals("Could not copy text.", ShadowToast.getTextOfLatestToast())
    }

    /** The size check keeps such a file off the clipboard, and Android can have less room than usual, so the button is safe on its own. */
    @Test
    fun theContentsOfAFile() {
        val screen = Beta33TouchScreen {
            FileSourceMenu(path = "build.log", contents = large, truncated = false, wordWrap = false, onToggleWordWrap = null)
        }
        try {
            screen.click("File actions")
            screen.click("Copy contents")
            assertTrue(screen.has("File actions"))
            assertEquals("Could not copy text.", ShadowToast.getTextOfLatestToast())
        } finally {
            screen.close()
        }
    }

    @Test
    fun aFileIsMeasuredAsAndroidSendsIt() {
        val preview = FilePreviewResult(FilePreviewMetaItem("build.log", totalBytes = 5_000_000, totalLines = 9_000, isBinary = false, truncated = true), slice = null)
        fun offered(text: String) = copyableText(preview, WorkspaceFileText(text, truncated = true)) != null
        assertFalse(offered(large))
        assertTrue(offered("가".repeat(200_000)))
        assertTrue(offered("a".repeat(400_000)))
        assertFalse(offered("a".repeat(400_001)))
    }
}
