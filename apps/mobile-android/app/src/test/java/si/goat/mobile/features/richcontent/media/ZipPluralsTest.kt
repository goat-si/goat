package si.goat.mobile.features.richcontent.media

import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.R
import java.time.Duration

/**
 * The two ZIP plurals follow RN's strings: the filter placeholder is "Filter 1 file" or "Filter {count} files"
 * (ZipArchiveView.tsx:475-476), the count "{count} files" (ZipArchiveView.tsx:273, 560). They are Android-only: both
 * catalog parity tests compare <string> entries, the iOS catalog holds no plural variations, and iOS has no ZIP
 * browser that would show them.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ZipPluralsTest {
    @After
    fun drainMainLooper() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    @Test
    fun thePluralsReadAsRnsStrings() {
        val resources = ApplicationProvider.getApplicationContext<android.content.Context>().resources
        assertEquals("Filter 1 file", resources.getQuantityString(R.plurals.files_zip_filter_placeholder, 1, 1))
        assertEquals("Filter 3 files", resources.getQuantityString(R.plurals.files_zip_filter_placeholder, 3, 3))
        assertEquals("1 file", resources.getQuantityString(R.plurals.files_zip_file_count, 1, 1))
        assertEquals("12 files", resources.getQuantityString(R.plurals.files_zip_file_count, 12, 12))
    }
}
