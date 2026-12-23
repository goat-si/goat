package si.goat.mobile.features.secrets

import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.devtools.CoreValueResult

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveSecretVaultCallsTest {
    @Test fun framesAndOutcomes() = runTest {
        var calls = 0; var method = ""; var frame = JSONObject(); var cid = ""
        var response: CoreValueResult<String> = CoreValueResult.Success("{\"value\":{\"secretIntake\":{\"routeTrust\":{\"kind\":\"local\"}}}}")
        var advertised: Boolean? = false
        val subject = LiveSecretVaultCalls({ m, p, id -> calls++; method = m; frame = p; cid = id; response }, "thread", { JSONObject().put("id", "machine") }) { advertised }
        assertEquals(SecretIntakeResult.Unsupported, subject.openIntake("request")); assertEquals(0, calls)
        advertised = null
        assertEquals(SecretIntakeResult.Failed, subject.openIntake("request")); assertEquals(0, calls)
        advertised = true
        assertTrue(subject.openIntake("request") is SecretIntakeResult.Reported)
        assertEquals("open_secret_intake", method); assertEquals("thread", frame.getString("threadId")); assertEquals("request", frame.getString("requestId")); assertEquals("machine", frame.getJSONObject("machine").getString("id"))
        response = CoreValueResult.Success("{}")
        assertEquals(SecretIntakeResult.Failed, subject.openIntake("request"))
        response = CoreValueResult.Success("{\"value\":{\"secret\":{\"id\":\"saved\"}}}")
        val saved = subject.saveSecret("name", "sensitive-value", "domain", "retry-id")
        assertEquals(SecretSaveResult.Saved("saved"), saved); assertFalse(saved.toString().contains("sensitive-value"))
        assertEquals("create_secret", method); assertEquals("retry-id", cid); assertEquals("global", frame.getString("scope")); assertEquals("name", frame.getString("name")); assertEquals("domain", frame.getString("domain")); assertEquals("sensitive-value", frame.getString("value"))
        response = CoreValueResult.Failure("rejected", errorCode = "permission_denied")
        assertEquals(SecretSaveResult.Refused, subject.saveSecret("n", "v", null, "x"))
        response = CoreValueResult.Failure("rejected", errorCode = "not_authorized")
        assertEquals(SecretSaveResult.Refused, subject.saveSecret("n", "v", null, "x"))
        response = CoreValueResult.Failure("lost")
        assertEquals(SecretSaveResult.Failed, subject.saveSecret("n", "v", null, "x"))
        assertEquals(SecretIntakeResult.Failed, subject.openIntake("request"))
    }
}
