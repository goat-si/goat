package si.goat.mobile.features.media

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.media.studio.isDeviceMediaUri
import si.goat.mobile.features.media.studio.mediaStudioHostKnown

/** Pass-7 rows N8-303 and N8-302. */
class MediaStudioEntryTest {
    @Test
    fun anUnpairedPhoneShowsConnectAHostInsteadOfALoadError() {
        // RN MobileMediaStudioScreen.tsx:107-129: without the environment there is nothing to load.
        assertFalse(mediaStudioHostKnown("env-1", hostIds = emptyList(), connectedEnvironmentId = null))
        assertFalse(mediaStudioHostKnown("", hostIds = listOf("env-1"), connectedEnvironmentId = "env-1"))
        assertFalse(mediaStudioHostKnown("env-1", hostIds = listOf("env-2"), connectedEnvironmentId = "env-2"))
        assertTrue(mediaStudioHostKnown("env-1", hostIds = listOf("env-1"), connectedEnvironmentId = null))
        assertTrue(mediaStudioHostKnown("env-1", hostIds = emptyList(), connectedEnvironmentId = "env-1"))
    }

    @Test
    fun deviceReferencePhotosAreReadOnThePhoneAndHostPathsFromTheHost() {
        // RN MobileMediaPromptCapsule.tsx:44-57,76-87 previews a picked photo from its local URI.
        assertTrue(isDeviceMediaUri("content://media/external/images/media/12"))
        assertTrue(isDeviceMediaUri("file:///data/user/0/si.goat.mobile/cache/pick.jpg"))
        assertFalse(isDeviceMediaUri("/api/media-gen/file/abc.png"))
        assertFalse(isDeviceMediaUri("https://example.com/a.png"))
    }
}
