package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.threads.detail.usageLimitContext

class Beta33CardCopyTest {
    @Test
    fun aLimitWithoutResetNamesNoTimeThatIsNotShown() {
        assertEquals("The provider did not say when this limit resets.", usageLimitContext(HOST_UNSAID))
        assertEquals("Codex: limit until Monday", usageLimitContext("Codex: limit until Monday"))
    }
}

/** USAGE_LIMIT_RESET_UNKNOWN_CONTEXT of goat2-host-ports. */
private const val HOST_UNSAID = "The provider did not say when this limit resets; GOAT checks again at the time shown."
