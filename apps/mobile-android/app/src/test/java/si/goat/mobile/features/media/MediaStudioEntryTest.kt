package si.goat.mobile.features.media

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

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
}
