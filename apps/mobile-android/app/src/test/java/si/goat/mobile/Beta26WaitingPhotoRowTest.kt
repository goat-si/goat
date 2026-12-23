package si.goat.mobile

import android.net.Uri
import androidx.compose.runtime.CompositionLocalProvider
import java.io.ByteArrayInputStream
import java.util.concurrent.CopyOnWriteArrayList
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.detail.ThreadAttachmentStrip

/**
 * Android Beta .26, A2: the photo of a waiting message comes from this phone. It is alone in its class and sandbox, because the picture is
 * still decoded on another thread when the test ends, and Compose would stay stuck for whatever test came next.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta26photo"])
class Beta26WaitingPhotoRowTest : Beta23BranchingHarness() {
    private val app get() = RuntimeEnvironment.getApplication()

    @Test
    fun a2_theRowOfAWaitingPhotoAsksThisPhone() {
        val host = Beta26ThreadScreenPartsTest.Host()
        val opened = CopyOnWriteArrayList<String>()
        shadowOf(app.contentResolver).registerInputStreamSupplier(Uri.parse("content://media/2")) { opened += "2"; ByteArrayInputStream(byteArrayOf(1)) }
        val photo = ComposerAttachment("local-2", "photo.png", AttachmentKind.IMAGE, "1 B", "content://media/2", "image/png", 1)
        shown({
            CompositionLocalProvider(LocalRichContentScope provides RichContentScope(host, HUB, rawThread, "Mac")) { ThreadAttachmentStrip(listOf(photo)) }
        }) {
            val end = System.nanoTime() + 5_000_000_000L
            while (opened.isEmpty() && System.nanoTime() < end) {
                Thread.sleep(10) // discipline-allow: test-fixed-sleep bounded poll that lets the IO read finish
                settle()
            }
            assertTrue("The picture was read here", opened.isNotEmpty())
            assertTrue(host.asked.isEmpty())
        }
    }
}
