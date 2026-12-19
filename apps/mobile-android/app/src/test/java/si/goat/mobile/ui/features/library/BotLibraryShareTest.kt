package si.goat.mobile.ui.features.library

import android.app.Activity
import android.content.Intent
import android.net.Uri
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.BotLibraryContent

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotLibraryShareTest {
    @Test fun sharedFileUsesPrivateProviderAndGrantsReadAccess() {
        val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
        shareBotLibraryFile(activity, "folder/report.txt", BotLibraryContent("text/plain", "sample".toByteArray()))
        val chooser = shadowOf(activity).nextStartedActivity
        val send = chooser.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)!!
        val uri = send.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)!!
        assertEquals("${activity.packageName}.bot-library", uri.authority)
        assertTrue(send.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION != 0)
        assertEquals("sample", activity.contentResolver.openInputStream(uri)!!.bufferedReader().use { it.readText() })
        activity.contentResolver.delete(uri, null, null)
    }
}
