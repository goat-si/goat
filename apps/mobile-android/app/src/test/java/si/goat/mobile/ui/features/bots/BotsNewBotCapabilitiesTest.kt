package si.goat.mobile.ui.features.bots

import org.junit.Assert.assertEquals
import org.junit.Test
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.bots.BotCreationAvailability
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.bots.BotCreationCapabilities

class BotsNewBotCapabilitiesTest {
    @Test fun clientsWithoutProfileCapabilitiesRejectOptionalOperations() = runTest {
        val baseline = object : GoatBotRosterClient {
            override val botRoster = MutableStateFlow(BotRosterSnapshot())
            override fun selectBotRosterMachine(id: String?) = CoreActionResult.Accepted
            override fun botCreationAvailability(id: String) = BotCreationAvailability(true)
            override suspend fun retryBotRoster() = CoreActionResult.Accepted
            override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String) = CoreValueResult.Failure("not implemented")
        }
        assertEquals(BotCreationCapabilities(), baseline.botCreationCapabilities("machine"))
        org.junit.Assert.assertThrows(UnsupportedOperationException::class.java) { baseline.botCreationModels("machine") }
        try {
            baseline.generateBotAvatar("machine", "helper")
            org.junit.Assert.fail("unsupported generation must fail")
        } catch (_: UnsupportedOperationException) { }
        try {
            baseline.uploadBotAvatar("machine", byteArrayOf(1), "image/png")
            org.junit.Assert.fail("unsupported upload must fail")
        } catch (_: UnsupportedOperationException) { }
    }
}
