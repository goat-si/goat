package si.goat.mobile.features.richcontent

import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.resetFileProviderFolders

/** Save file writes the shared file on the IO dispatcher, never on the main thread (audit N6-210). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class RichContentSharingBackgroundTest {
    @Before
    fun forgetEarlierCacheFolders() = resetFileProviderFolders()

    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    private class RecordingDispatcher : CoroutineDispatcher() {
        val threads = mutableListOf<Boolean>()
        override fun dispatch(context: CoroutineContext, block: Runnable) {
            Dispatchers.IO.dispatch(context) {
                threads += Looper.myLooper() == Looper.getMainLooper()
                block.run()
            }
        }
    }

    @Test
    fun theFileIsWrittenOnTheGivenDispatcherAndTheShareSheetOpens() {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val io = RecordingDispatcher()
        val shared = runBlocking { RichContentSharing.shareBytesInBackground(context, "notes.md", "text/markdown", "hi".toByteArray(), io) }
        assertTrue(shared)
        assertEquals(1, io.threads.size)
        assertFalse(io.threads.single())
        val written = File(context.cacheDir, "rich-content-shares").walkTopDown().filter { it.isFile }.toList()
        assertEquals(listOf("notes.md"), written.map { it.name })
    }
}
