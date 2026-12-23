package si.goat.mobile.features.settings.bot.connectapps

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.settings.provideraccounts.ProviderAccountRecord

/** Which question a provider gets. Everything the phone cannot tell for certain gets the careful one. */
class GoogleDataPolicyTest {
    private fun provider(driver: String, source: String? = "subscription_oauth", plan: String? = null, email: String? = "a@b.c", label: String? = null, endpoint: String? = null, key: String? = null) =
        ProviderAccountRecord(
            instanceId = driver, driver = driver, displayName = driver, enabled = true, installed = true, authStatus = "authenticated", email = email,
            authSource = source, planTier = plan, authLabel = label, endpoint = endpoint, accountKey = key,
        )

    private fun branch(provider: ProviderAccountRecord?) = aiRecipientOf(provider).branch

    @Test
    fun personalPlansAndEverythingUnknownNeedTheBox() {
        val personal = listOf(
            null, provider("codex", plan = "plus"), provider("codex", plan = "pro"), provider("codex", plan = "unknown"), provider("codex", source = null), provider("claudeAgent", plan = "max"),
            provider("claudeAgent"), provider("grok", source = null), provider("muse"),
            provider("codex", source = "byok_api_key", endpoint = "http://127.0.0.1:8080"),
        )
        personal.forEach { assertEquals("$it", AiTransferBranch.PERSONAL_PLAN_CONFIRM, branch(it)) }
    }

    @Test
    fun onlyConfirmedKeysAndBusinessPlansSkipTheBox() {
        val commercial = listOf(
            provider("codex", source = "byok_api_key"), provider("codex", plan = "enterprise"), provider("codex", plan = "Team"), provider("claudeAgent", source = "byok_api_key"),
            provider("claudeAgent", plan = "enterprise"), provider("grok", source = "byok_api_key"), provider("claudeAgent", source = "cloud_iam", label = "Amazon Bedrock"),
        )
        commercial.forEach { assertEquals("$it", AiTransferBranch.COMMERCIAL_OR_API_CONFIRM, branch(it)) }
        assertEquals("Amazon Bedrock", aiRecipientOf(commercial.last()).company)
    }

    @Test
    fun anAiThatCannotBeCheckedIsBlockedWithItsReasonAndALocalModelIsFree() {
        val blocked = listOf(
            provider("antigravity", source = "byok_api_key") to AiBlockReason.GEMINI_KEY_BILLING, provider("antigravity") to AiBlockReason.ANTIGRAVITY_PERSONAL,
            provider("cursor") to AiBlockReason.PROVIDER_TRAINING, provider("grok") to AiBlockReason.PROVIDER_TRAINING, provider("opencode", source = "byok_api_key") to AiBlockReason.GEMINI_KEY_POSSIBLE,
        )
        blocked.forEach { (provider, reason) -> assertEquals("$provider", AiTransferBranch.BLOCKED to reason, aiRecipientOf(provider).let { it.branch to it.blockReason }) }
        assertEquals(AiTransferBranch.LOCAL_ONLY, branch(provider("opencode", source = "local_offline")))
    }

    @Test
    fun theFingerprintFollowsProviderAccountAndPlanAndHidesThem() {
        val base = provider("codex", plan = "plus", key = "org-1")
        val same = aiRecipientOf(base).fingerprint
        assertEquals(same, aiRecipientOf(base.copy(version = "2", message = "x")).fingerprint)
        listOf(base.copy(planTier = "pro"), base.copy(email = "x@y.z"), base.copy(accountKey = "org-2"), base.copy(driver = "claudeAgent"), base.copy(authSource = "byok_api_key"))
            .forEach { assertNotEquals("$it", same, aiRecipientOf(it).fingerprint) }
        assertEquals("Only a digest", 64, same.length)
        assertEquals("", aiRecipientOf(null).fingerprint)
    }

    @Test
    fun anAddressOfItsOwnHidesWhoGetsTheData() {
        assertNull(aiRecipientOf(provider("codex", endpoint = "https://proxy.example")).company)
        assertEquals("OpenAI", aiRecipientOf(provider("codex")).company)
        assertEquals("Anthropic", aiRecipientOf(provider("claudeAgent")).company)
        assertEquals("xAI", aiRecipientOf(provider("grok")).company)
    }
}
