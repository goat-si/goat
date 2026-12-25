package si.goat.mobile.features.secrets

import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.rpc.RPC_OUTCOME_UNKNOWN
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxSecretKind

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class RemoteVaultTest {
    private val site = "https://deploy.example"
    private val expected = RemoteVaultItem("sec_1", "DEPLOY_KEY", site, "node-a", "Mac Studio")
    private fun item(vararg changes: Pair<String, Any>) = JSONObject()
        .put("itemId", "sec_1").put("label", "DEPLOY_KEY").put("canonicalOrigin", site).put("kind", "secret").put("hostId", "node-a")
        .put("hostName", "Mac Studio").put("updatedAt", "2026-12-24T00:00:00Z").put("allowCrossMachineAutoTransfer", false)
        .apply { changes.forEach { (key, value) -> put(key, value) } }
    private fun reply(vararg items: JSONObject) = JSONObject().put("remoteVault", JSONObject().put("items", JSONArray(items.toList())))

    @Test fun readsNameAndPlaceAndDropsAnythingElse() {
        assertEquals(listOf(expected), parseRemoteVaultItems(reply(item()), site))
        assertEquals(listOf(expected), parseRemoteVaultItems(JSONObject().put("value", reply(item())), site))
        assertEquals(16, parseRemoteVaultItems(reply(*Array(40) { item() }), site).size)
        for (change in listOf<Pair<String, Any>>(
            "value" to "canary", "username" to "alice", "ciphertext" to "x", "canonicalOrigin" to "https://deploy.example:8443",
            "kind" to "login", "hostId" to " ", "label" to 5,
        )) assertEquals(change.first, emptyList<RemoteVaultItem>(), parseRemoteVaultItems(reply(item(change)), site))
        assertEquals(emptyList<RemoteVaultItem>(), parseRemoteVaultItems(null, site))
    }

    @Test fun onlyOneValueCanBeSent() {
        assertTrue(maySendRemoteVaultItem(InboxSecretKind.SECRET))
        assertFalse(maySendRemoteVaultItem(InboxSecretKind.LOGIN))
        assertTrue(mayUseRemoteVault(InboxSecretKind.LOGIN, false, null, site))
        assertFalse(mayUseRemoteVault(InboxSecretKind.SECRET, true, null, site))
        assertFalse(mayUseRemoteVault(InboxSecretKind.SECRET, false, "file", site))
        assertFalse(mayUseRemoteVault(InboxSecretKind.SECRET, false, null, null))
        assertFalse(mayUseRemoteVault(InboxSecretKind.CARD, false, null, site))
    }

    @Test fun framesAndOutcomes() = runTest {
        val sent = mutableListOf<JSONObject>()
        var response: CoreValueResult<String> = CoreValueResult.Success(reply(item()).toString())
        var supported = false
        val calls = LiveRemoteVaultCalls({ transport, method, params, _ ->
            assertEquals("hub" to "remote_vault", transport to method)
            sent += params
            response
        }, "thread") { supported }
        val path = SecretAnswerPath(transport = "hub", machine = """{"nodeId":"b","name":"Linux B"}""")

        assertEquals(emptyList<RemoteVaultItem>(), calls.locate(path, "req", site))
        assertEquals(RemoteVaultFailure.OUTDATED, calls.use(path, "req", expected, RemoteVaultAction.SEND_ONCE))
        assertTrue(sent.isEmpty())
        supported = true
        assertEquals(emptyList<RemoteVaultItem>(), calls.locate(path.copy(transport = " "), "req", site))
        assertTrue(sent.isEmpty())

        assertEquals(listOf(expected), calls.locate(path, "req", site))
        assertEquals("b", sent.last().getJSONObject("machine").getString("nodeId"))
        assertNull(calls.use(path, "req", expected, RemoteVaultAction.RUN_THERE))
        assertEquals(setOf("type", "vaultHost", "itemId"), sent.last().getJSONObject("action").keys().asSequence().toSet())
        assertNull(calls.use(path, "req", expected, RemoteVaultAction.SEND_ONCE))
        val action = sent.last().getJSONObject("action")
        assertEquals(listOf("transfer_once", "sec_1", site), listOf("type", "itemId", "canonicalOrigin").map(action::getString))
        assertEquals("node-a", action.getJSONObject("vaultHost").getString("nodeId"))

        for ((reason, failure) in listOf(
            "approve_on_vault_host" to RemoteVaultFailure.APPROVE_THERE, "already_answered" to RemoteVaultFailure.REQUEST_CLOSED,
            "peer_unreachable" to RemoteVaultFailure.FAILED, null to RemoteVaultFailure.UNKNOWN,
            RPC_OUTCOME_UNKNOWN to RemoteVaultFailure.UNKNOWN, "unknown_outcome" to RemoteVaultFailure.UNKNOWN,
        )) {
            response = CoreValueResult.Failure("no", errorCode = reason)
            assertEquals(failure, calls.use(path, "req", expected, RemoteVaultAction.SEND_ONCE))
        }
        val text = RemoteVaultText(true, "Linux B")
        assertFalse("보내지 않았어요" in text.failed(RemoteVaultFailure.UNKNOWN, "A"))
        assertEquals("이 항목은 Mac Studio에 저장돼 있어요. 지금 작업은 Linux B에서 하고 있어요.", text.saved("Mac Studio"))
    }

    @Test fun onlyAHostThatSaysSoIsAsked() {
        fun status(flag: Any?) = JSONObject().put("type", "host_status").put("remoteVault", flag)
        RemoteVaultHosts.record("a", status(true))
        RemoteVaultHosts.record("b", status(null))
        RemoteVaultHosts.record("c", status(true).put("machine", JSONObject()))
        assertEquals(listOf(true, false, false), listOf("a", "b", "c").map(RemoteVaultHosts::supports))
        RemoteVaultHosts.record("a", status(null))
        assertFalse(RemoteVaultHosts.supports("a"))
    }
}
