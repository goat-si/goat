package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.features.richcontent.chart.ChartJsonParseResult
import si.goat.mobile.features.richcontent.chart.ChartJsonType
import si.goat.mobile.features.richcontent.chart.parseChartJson
import si.goat.mobile.features.threads.detail.MarkdownBlock
import si.goat.mobile.features.threads.detail.ThreadMarkdownBlockCache
import si.goat.mobile.features.threads.detail.buildInlineMarkdownPresentation
import java.io.File
import java.util.concurrent.ConcurrentHashMap

@OptIn(ExperimentalCoroutinesApi::class)
abstract class Beta14SupervisorFixtures {

    protected class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    protected val mainDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
        ThreadMarkdownBlockCache.clearForTests()
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    internal fun host(id: String): PersistedPairedHost = PersistedPairedHost(
        environmentId = id,
        label = "Host $id",
        deviceId = "dev-$id",
        nodeId = "node-$id",
        remoteNoisePubB64 = "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=",
        relays = listOf("wss://relay.example.test"),
        direct = emptyList(),
        routeKind = ConnectionRouteKind.PEN_RELAY,
    )

    protected fun seedHosts(store: InMemorySecretStore, ids: List<String>) {
        val arr = JSONArray()
        for (id in ids) {
            arr.put(
                JSONObject()
                    .put("environmentId", id)
                    .put("label", "Host $id")
                    .put("nodeId", "node-$id")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev-$id")
                    .put("relays", JSONArray().put("wss://relay.example.test"))
                    .put("direct", JSONArray()),
            )
        }
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, arr.toString())
    }

}
