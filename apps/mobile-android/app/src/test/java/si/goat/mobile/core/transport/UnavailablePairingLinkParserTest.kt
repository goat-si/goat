package si.goat.mobile.core.transport

import org.junit.Assert.assertEquals
import org.junit.Test

class UnavailablePairingLinkParserTest {
    @Test
    fun rejectsWhenNativeParserIsUnavailable() {
        assertEquals(
            PairingParseResult.Invalid("Invalid or unsupported pairing link."),
            UnavailablePairingLinkParser.parse(),
        )
    }
}
