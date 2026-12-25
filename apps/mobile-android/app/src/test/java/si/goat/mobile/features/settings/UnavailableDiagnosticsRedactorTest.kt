package si.goat.mobile.features.settings

import org.junit.Assert.assertEquals
import org.junit.Test

class UnavailableDiagnosticsRedactorTest {
    @Test
    fun neverReturnsOriginalDiagnosticText() {
        assertEquals("[REDACTED]", UnavailableDiagnosticsRedactor.redactDiagnosticsText("secret text"))
        assertEquals("[REDACTED]", UnavailableDiagnosticsRedactor.redactDiagnosticsJson("{\"token\":\"secret\"}"))
    }
}
