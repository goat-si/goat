package si.goat.mobile.core.transport

import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.pairing.pairing.PullRequestRouting
import si.goat.mobile.features.pairing.pairing.PullRequestRouting.OFF
import si.goat.mobile.features.pairing.pairing.PullRequestRouting.READ
import si.goat.mobile.features.pairing.pairing.PullRequestRouting.READ_WRITE
import si.goat.mobile.features.prs.EarlierPullRequestRouting

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class EarlierPullRequestRoutingTest {
    private var storageWorks = true
    private val stored = HashMap<String, String>()
    private val store = object : SecureSecretStore {
        override fun getString(key: String) = stored[key]
        override fun putString(key: String, value: String): Boolean = storageWorks.also { if (it) stored[key] = value }
        override fun remove(key: String) = stored.remove(key) != null
        override fun contains(key: String) = key in stored
    }
    private val earlier = HashMap<String, PullRequestRouting>()

    private fun pairing() = LiveGoatCoreClientPairing(
        bridge = FakeNativeClientBridge(), penChannel = PenChannel.RELEASE, secretStore = store, onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
    ).apply {
        earlierRouting = object : EarlierPullRequestRouting {
            override fun choice(environmentId: String) = earlier[environmentId]
            override fun forget(environmentId: String) { earlier.remove(environmentId) }
        }
    }

    @Test
    fun theOnlyKnownChoiceMovesOverAndIsForgotten() {
        earlier["a"] = READ
        assertEquals(READ, pairing().getPullRequestRouting("a"))
        assertEquals(emptyMap<String, PullRequestRouting>(), earlier)
        assertEquals(READ, pairing().getPullRequestRouting("a"))
    }

    @Test
    fun ofTwoChoicesTheNarrowerOneStays() {
        stored[LiveGoatCoreClientPairing.KEY_PR_ROUTING] = """{"a":"read-write","b":"read"}"""
        earlier += mapOf("a" to OFF, "b" to READ_WRITE)
        assertEquals(OFF, pairing().getPullRequestRouting("a"))
        assertEquals(READ, pairing().getPullRequestRouting("b"))
        assertEquals(OFF, pairing().getPullRequestRouting("a"))
    }

    @Test
    fun aNewChoiceWinsOverAnEarlierOne() {
        earlier += mapOf("a" to OFF, "b" to READ_WRITE)
        val pairing = pairing()
        pairing.setPullRequestRouting("a", READ_WRITE)
        pairing.setPullRequestRouting("b", OFF)
        assertEquals(READ_WRITE, pairing.getPullRequestRouting("a"))
        assertEquals(OFF, pairing.getPullRequestRouting("b"))
    }

    @Test
    fun anEarlierChoiceIsKeptUntilItIsSaved() {
        earlier["a"] = READ
        storageWorks = false
        assertEquals(READ, pairing().getPullRequestRouting("a"))
        assertEquals(mapOf("a" to READ), earlier)
    }

    @Test
    fun aRemovedComputerLeavesNoEarlierChoiceBehind() {
        stored[LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS] =
            """[{"environmentId":"a","label":"Mac","nodeId":"node-a","remoteNoisePubB64":"IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=","deviceId":"phone-1","relays":["wss://relay.example"],"direct":[]}]"""
        earlier["a"] = READ_WRITE
        val pairing = pairing()
        pairing.loadPersistedHosts()
        assertEquals(true, pairing.removeHost("a"))
        assertEquals(OFF, pairing.getPullRequestRouting("a"))
    }
}
