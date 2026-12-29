package si.goat.mobile.crash

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.view.View
import android.view.ViewGroup
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsConfiguration
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowClipboardManager
import org.robolectric.shadows.ShadowLooper
import org.robolectric.shadows.ShadowToast
import java.util.concurrent.TimeUnit
import si.goat.mobile.Beta33NoMagnifier
import si.goat.mobile.Beta33TouchScreen
import si.goat.mobile.designsystem.components.ClipboardWithLimit
import si.goat.mobile.designsystem.components.GuardedClipboard
import si.goat.mobile.features.bots.work.BotImagePasteTarget
import si.goat.mobile.features.inbox.HandoffExpiringClipboard
import si.goat.mobile.features.prs.detail.copyToClipboard
import si.goat.mobile.features.prs.files.copyDiffLine
import si.goat.mobile.features.prs.list.copyPullRequestUrl
import si.goat.mobile.features.richcontent.selection.MessageSelectionContainer
import si.goat.mobile.features.threads.detail.MarkdownMessageBody

/** A clipboard service that takes one copy and refuses everything after it. */
@Implements(ClipboardManager::class)
class ClipboardThatGoesAway : ShadowClipboardManager() {
    private var copies = 0

    @Implementation
    override fun setPrimaryClip(clip: ClipData) {
        if (copies++ > 0) throw SecurityException("refused")
        super.setPrimaryClip(clip)
    }

    @Implementation
    override fun clearPrimaryClip(): Unit = throw SecurityException("refused")
}

/** Copying a text that does not fit one binder call must not end the app, whichever button or selection it comes from. */
@RunWith(RobolectricTestRunner::class)
@Config(
    sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi",
    shadows = [Beta33NoMagnifier::class, ClipboardWithLimit::class],
)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class LargeCopyEverywhereTest {
    private val context: Context = RuntimeEnvironment.getApplication()
    private val large = ("가".repeat(499) + "\n").repeat(720)

    private fun assertSaid(copy: () -> Unit) {
        ShadowToast.reset()
        copy()
        assertEquals("Could not copy text.", ShadowToast.getTextOfLatestToast())
    }

    @Test
    fun theCopyFunctionsOfPullRequests() {
        assertSaid { copyDiffLine(context, large) }
        assertSaid { copyPullRequestUrl(context, large) }
        assertSaid { copyToClipboard(context, large) }
    }

    @Test
    fun theSelectedWordsOfAMessage() {
        val screen = Beta33TouchScreen { MessageSelectionContainer { BasicText(large) } }
        try {
            screen.longPress(screen.placeOf("가"))
            screen.toolbarClick("Select all")
            assertSaid { screen.toolbarClick("Copy") }
        } finally {
            screen.close()
        }
    }

    private fun Beta33TouchScreen.field(): SemanticsConfiguration {
        fun root(view: View): ViewRootForTest? = view as? ViewRootForTest
            ?: (view as? ViewGroup)?.let { group -> (0 until group.childCount).firstNotNullOfOrNull { root(group.getChildAt(it)) } }
        return checkNotNull(root(activity.window.decorView)).semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
            .first { it.config.getOrNull(SemanticsActions.SetText) != null }.config
    }

    /** A field deletes what it cuts whether or not the copy worked, so everything that fits one binder call must reach the clipboard. */
    @Test
    fun cuttingALongTextOutOfAFieldKeepsItOnTheClipboard() = assertCutIsKept { field -> field() }

    /** The composer of a bot puts a clipboard of its own around its field. */
    @Test
    fun cuttingALongTextOutOfTheComposerOfABotKeepsItOnTheClipboard() = assertCutIsKept { field -> BotImagePasteTarget(onImages = null, content = field) }

    private fun assertCutIsKept(around: @Composable (@Composable () -> Unit) -> Unit) {
        val text = ("가".repeat(499) + "\n").repeat(200)
        var written by mutableStateOf(text)
        val screen = Beta33TouchScreen { GuardedClipboard { around { BasicTextField(written, { written = it }) } } }
        try {
            screen.field()[SemanticsActions.SetSelection].action!!.invoke(0, text.length, false)
            screen.settle()
            screen.field()[SemanticsActions.CutText].action!!.invoke()
            screen.settle()
            assertEquals("", written)
            assertEquals(text, screen.clipboard())
        } finally {
            screen.close()
        }
    }

    /** The block wrote the code itself and then asked its message to write it again. */
    @Test
    fun theCopyButtonOfACodeBlockWritesOnce() {
        val asked = mutableListOf<String>()
        val screen = Beta33TouchScreen { MarkdownMessageBody("```kotlin\nval a = 1\n```", onCopyCode = { asked += it }) }
        try {
            screen.click("Copy")
            assertEquals(listOf("val a = 1"), asked)
            assertNull(screen.clipboard())
        } finally {
            screen.close()
        }
    }

    @Test
    fun aHandoffValueThatDoesNotFitIsNotSaidToBeCopied() {
        assertSaid { assertFalse(HandoffExpiringClipboard(context).copySensitive("Command", large)) }
    }

    @Test
    @Config(shadows = [ClipboardThatGoesAway::class])
    fun aHandoffValueThatCannotBeClearedLater() {
        val clipboard = HandoffExpiringClipboard(context)
        clipboard.copySensitive("Verification code", "WXYZ-9876")
        ShadowToast.reset()
        clipboard.clearNow()
        assertNull("Nobody is there to read it", ShadowToast.getTextOfLatestToast())
    }

    /** The timer runs for the whole app, long after the row that started it. */
    @Test
    fun anErrorWhenAHandoffValueExpiresStaysInItsTimer() {
        val uncaught = mutableListOf<Throwable>()
        val thread = Thread.currentThread()
        val before = thread.uncaughtExceptionHandler
        thread.setUncaughtExceptionHandler { _, error -> uncaught += error }
        try {
            HandoffExpiringClipboard(context, ttlMs = 1_000L).copySensitive("Verification code", "WXYZ-9876") { error("the row is gone") }
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS)
        } finally {
            thread.uncaughtExceptionHandler = before
        }
        assertEquals(emptyList<Throwable>(), uncaught)
    }
}
