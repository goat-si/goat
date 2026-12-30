package si.goat.mobile.features.media

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.media.studio.isDeviceMediaUri

/** Pass-7 rows N8-303 and N8-302. */
class MediaStudioEntryTest {
    @Test
    fun deviceReferencePhotosAreReadOnThePhoneAndHostPathsFromTheHost() {
        // RN MobileMediaPromptCapsule.tsx:44-57,76-87 previews a picked photo from its local URI.
        assertTrue(isDeviceMediaUri("content://media/external/images/media/12"))
        assertTrue(isDeviceMediaUri("file:///data/user/0/si.goat.mobile/cache/pick.jpg"))
        assertFalse(isDeviceMediaUri("/api/media-gen/file/abc.png"))
        assertFalse(isDeviceMediaUri("https://example.com/a.png"))
    }
}
