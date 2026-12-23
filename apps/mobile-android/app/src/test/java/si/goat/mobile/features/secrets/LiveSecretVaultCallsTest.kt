package si.goat.mobile.features.secrets

import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxSecretReply

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveSecretVaultCallsTest {
    @Test fun framesAndOutcomes() = runTest {
        var calls = 0; var transport = ""; var method = ""; var frame = JSONObject(); var cid = ""
        var response: CoreValueResult<String> = CoreValueResult.Success("{\"value\":{\"secretIntake\":{\"routeTrust\":{\"kind\":\"local\"}}}}")
        var advertised: Boolean? = false
        val subject = LiveSecretVaultCalls({ t, m, p, id -> calls++; transport = t; method = m; frame = p; cid = id; response }, "thread") { advertised }
        val path = SecretAnswerPath(transport = "hub", machine = """{"id":"machine"}""")
        assertEquals(SecretIntakeResult.Unsupported, subject.openIntake(path, "request")); assertEquals(0, calls)
        advertised = null
        assertEquals(SecretIntakeResult.Failed, subject.openIntake(path, "request")); assertEquals(0, calls)
        advertised = true
        assertTrue(subject.openIntake(path, "request") is SecretIntakeResult.Reported)
        assertEquals("open_secret_intake", method); assertEquals("thread", frame.getString("threadId")); assertEquals("request", frame.getString("requestId")); assertEquals("machine", frame.getJSONObject("machine").getString("id"))
        response = CoreValueResult.Success("{}")
        assertEquals(SecretIntakeResult.Failed, subject.openIntake(path, "request"))
        response = CoreValueResult.Success("{\"value\":{\"secret\":{\"id\":\"saved\"}}}")
        val saved = subject.saveSecret(path, "name", "sensitive-value", "domain", "retry-id")
        assertEquals(SecretSaveResult.Saved("saved"), saved); assertFalse(saved.toString().contains("sensitive-value"))
        assertEquals("create_secret", method); assertEquals("retry-id", cid); assertEquals("global", frame.getString("scope")); assertEquals("name", frame.getString("name")); assertEquals("domain", frame.getString("domain")); assertEquals("sensitive-value", frame.getString("value"))
        response = CoreValueResult.Failure("rejected", errorCode = "permission_denied")
        assertEquals(SecretSaveResult.Refused, subject.saveSecret(path, "n", "v", null, "x"))
        response = CoreValueResult.Failure("rejected", errorCode = "not_authorized")
        assertEquals(SecretSaveResult.Refused, subject.saveSecret(path, "n", "v", null, "x"))
        response = CoreValueResult.Failure("lost")
        assertEquals(SecretSaveResult.Failed, subject.saveSecret(path, "n", "v", null, "x"))
        assertEquals(SecretIntakeResult.Failed, subject.openIntake(path, "request"))
        assertEquals(CoreActionResult.Rejected("lost"), subject.answer(path, "request", InboxSecretReply.Save("typed")))
        assertEquals("answer_secret_request", method); assertEquals("hub", transport)
        assertEquals("machine", frame.getJSONObject("machine").getString("id")); assertEquals("typed", frame.getJSONObject("answer").getString("secret"))
        response = CoreValueResult.Success("{}")
        assertEquals(CoreActionResult.Accepted, subject.answer(path.copy(machine = null), "request", InboxSecretReply.Save("typed")))
        assertFalse(frame.has("machine"))
        // Without a connection nothing may go out on the one that happens to be active.
        val before = calls
        for (nowhere in listOf(path.copy(transport = null), path.copy(transport = " "))) {
            assertTrue(subject.answer(nowhere, "request", InboxSecretReply.Save("typed")) is CoreActionResult.Unavailable)
            assertEquals(SecretIntakeResult.Failed, subject.openIntake(nowhere, "request"))
            assertEquals(SecretSaveResult.Failed, subject.saveSecret(nowhere, "n", "v", null, "x"))
        }
        assertEquals(before, calls)
    }
}
