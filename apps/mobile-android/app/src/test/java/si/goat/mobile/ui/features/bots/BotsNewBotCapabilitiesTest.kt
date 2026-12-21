package si.goat.mobile.ui.features.bots

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertArrayEquals
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.bots.BotCreationAvailability
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.bots.BotCreationCapabilities
import si.goat.mobile.preview.PreviewGoatCoreClient

class BotsNewBotCapabilitiesTest {
    @Test fun unsupportedCapabilitiesHideAdditionalControls() {
        val capabilities = BotCreationCapabilities()
        assertFalse(capabilities.models)
        assertFalse(capabilities.accent)
        assertFalse(capabilities.generateAvatar)
        assertFalse(capabilities.uploadAvatar)
    }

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

    @Test fun previewExposesAllNewBotControlsAndModels() {
        val client = PreviewGoatCoreClient()
        val capabilities = client.botCreationCapabilities("host-mac-lan")
        assertTrue(capabilities.models)
        assertTrue(capabilities.accent)
        assertTrue(capabilities.generateAvatar)
        assertTrue(capabilities.uploadAvatar)
        assertTrue(client.botCreationModels("host-mac-lan").isNotEmpty())
    }
    @Test fun previewUploadsAndRetrievesImageBytes() = runTest {
        val client = PreviewGoatCoreClient()
        val environment = client.botRoster.value.environmentId!!
        val bytes = client.botAvatarImage(environment, client.generateBotAvatar(environment, "A helper"))
        val url = client.uploadBotAvatar(environment, bytes, "image/png")
        assertArrayEquals(bytes, client.botAvatarImage(environment, url))
    }
    @Test fun invalidProfileIsRejectedBeforeCreatingABot() = runTest {
        val client = PreviewGoatCoreClient()
        val environment = client.botRoster.value.environmentId!!
        val before = client.botRoster.value.entries.size
        val result = client.createBotWithProfile(environment, BotCreationProfile("Bad image", "", "bean", avatarImageUrl = "missing"), "bad-image")
        assertTrue(result is CoreValueResult.Failure)
        assertEquals(before, client.botRoster.value.entries.size)
    }
    @Test fun previewCreationPersistsSelectedProfileAndImage() = runTest {
        val client = PreviewGoatCoreClient()
        val environment = client.botRoster.value.environmentId!!
        val image = client.generateBotAvatar(environment, "A friendly robot")
        val model = client.botCreationModels(environment).first()
        val profile = BotCreationProfile("Visual helper", "Help", "bean", "#B4644A", image, model.id, "rounded")
        val result = client.createBotWithProfile(environment, profile, "preview-profile-test")
        assertTrue(result is CoreValueResult.Success)
        val created = (result as CoreValueResult.Success).value
        assertEquals(model.label, client.observeThread(created.sessionThreadId).value?.modelLabel)
        val bot = client.botRoster.value.entries.first { it.name == "Visual helper" }
        assertEquals("#B4644A", bot.avatarColor)
        assertEquals(image, bot.avatarImageUrl)
        assertEquals("rounded", bot.avatarCrop)
        assertNotNull(client.botAvatarImage(environment, image))
    }
}
