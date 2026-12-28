package si.goat.mobile.features.settings.bot.connectapps

import java.security.MessageDigest
import org.json.JSONObject
import si.goat.mobile.features.bots.string
import si.goat.mobile.features.settings.provideraccounts.ProviderAccountRecord

/** What has to happen before Google data may go to the AI in use. The names are those of the shared policy (owner, 2026-12-23). */
enum class AiTransferBranch(val wire: String) {
    /** Personal plans, and every plan GOAT cannot tell: the person says that training is off. */
    PERSONAL_PLAN_CONFIRM("personal_plan_confirm"),

    /** The computer sends this AI no Google data, for one of [AiBlockReason]. The screen says why and never offers to connect. */
    BLOCKED("free_gemini_blocked"),

    /** An API key or a business plan of a provider that does not train on it by default: a plain yes to the transfer. */
    COMMERCIAL_OR_API_CONFIRM("commercial_or_api_confirm"),

    /** The model runs on the computer, so nothing leaves it and nothing is asked. */
    LOCAL_ONLY("local_only"),
}

/** Why an AI gets no Google data. The policy keeps one name for all of them, so the reason picks the words. */
enum class AiBlockReason(val wire: String) {
    GEMINI_KEY_BILLING("gemini_api_key_unverified_billing"),
    ANTIGRAVITY_PERSONAL("antigravity_personal_telemetry_unverified"),
    PROVIDER_TRAINING("unverified_provider_training_policy"),
    GEMINI_KEY_POSSIBLE("gemini_key_not_ruled_out"),
    UNKNOWN("unknown_provider_or_plan"),
    ;

    companion object {
        /** A reason that is missing or new says only that the provider or plan could not be checked. */
        fun of(wire: String?): AiBlockReason = entries.firstOrNull { it.wire == wire } ?: UNKNOWN
    }
}

/** The AI that would get the data. Null names mean that the phone does not know them. */
internal data class AiRecipient(
    val branch: AiTransferBranch = AiTransferBranch.PERSONAL_PLAN_CONFIRM,
    val aiName: String? = null,
    val company: String? = null,
    /** The provider's own page on turning training off. */
    val trainingHelpUrl: String? = null,
    /** Provider, account and plan in one value. A yes counts for exactly this. Empty while the provider is unknown. */
    val fingerprint: String = "",
    /** The provider entry of the bot, which a statement about its key names. */
    val providerInstanceId: String? = null,
    val botId: String? = null,
    /** True when [fingerprint] is the computer's own, which then keeps the yes and checks it on every use. */
    val fromComputer: Boolean = false,
    /** The computer takes the person's word that this Gemini key is a paid one. */
    val canAttestPaidKey: Boolean = false,
    /** Set only for [AiTransferBranch.BLOCKED]. */
    val blockReason: AiBlockReason? = null,
)

/**
 * The computer's own ruling (goat2-contracts GoogleAiTransferPolicyState). Its accountId is a digest that belongs on no screen, so it is
 * not even read.
 */
internal data class HostAiTransfer(
    val branch: AiTransferBranch, val blockReason: AiBlockReason? = null, val providerId: String? = null, val providerInstanceId: String? = null,
    val fingerprint: String? = null, val canAttestPaidKey: Boolean = false,
) {
    companion object {
        /** Reads GoogleAiTransferState of the shared core, which has already settled policies this version does not know. */
        fun parse(state: JSONObject): HostAiTransfer {
            // A ruling without a policy cannot be read, so nothing goes out on it.
            val branch = if (state.isNull("policy")) AiTransferBranch.BLOCKED
            else AiTransferBranch.entries.firstOrNull { it.wire == state.optString("policy") } ?: AiTransferBranch.PERSONAL_PLAN_CONFIRM
            val reason = if (branch == AiTransferBranch.BLOCKED) AiBlockReason.of(state.string("reason")) else null
            val fingerprint = state.optJSONObject("fingerprint")
            return HostAiTransfer(
                branch, reason, fingerprint?.string("providerId"), state.string("providerInstanceId"), fingerprint?.string("hostFingerprint"),
                canAttestPaidKey = reason == AiBlockReason.GEMINI_KEY_BILLING && state.optBoolean("canAttestPaidGeminiKey") && !state.optBoolean("paidGeminiKeyAttested", true),
            )
        }
    }
}

/** The computer's ruling for the bot when it sends one, with the names the phone knows. The closest ruling counts: the bot's, then its
 * provider's, then the general one. When the computer sent rules for bots that cannot be read, the stricter one for unlisted bots counts for
 * each of them. An older computer leaves the phone's own reading. */
internal fun ConnectAppsInput.recipientFor(local: AiRecipient): AiRecipient {
    val ruling = local.botId?.let { bot -> aiTransferPerBot[bot] ?: aiTransferUnlistedBot.takeIf { it != aiTransfer } }
        ?: local.providerInstanceId?.let(aiTransferPerProvider::get) ?: aiTransfer ?: return local
    val named = ruling.providerId?.let(::knownAi)
    // A provider the phone has no name for is not given the name of another one.
    val same = ruling.providerId == null || (named != null && named.name == local.aiName) ||
        (ruling.providerInstanceId != null && ruling.providerInstanceId == local.providerInstanceId)
    return AiRecipient(
        branch = ruling.branch,
        blockReason = ruling.blockReason,
        aiName = if (same) local.aiName else named?.name,
        company = if (same) local.company else named?.company,
        trainingHelpUrl = if (same) local.trainingHelpUrl else named?.helpUrl,
        fingerprint = ruling.fingerprint ?: local.fingerprint,
        providerInstanceId = ruling.providerInstanceId ?: local.providerInstanceId,
        botId = local.botId,
        fromComputer = ruling.fingerprint != null,
        canAttestPaidKey = ruling.canAttestPaidKey && ruling.fingerprint != null,
    )
}

private class KnownAi(val name: String, val company: String, val helpUrl: String)

private val KNOWN_AIS = mapOf(
    "codex" to KnownAi("ChatGPT", "OpenAI", "https://help.openai.com/en/articles/7730893-data-controls-in-chatgpt"),
    "claude" to KnownAi("Claude", "Anthropic", "https://privacy.claude.com/en/articles/12109829-how-do-i-change-my-model-improvement-privacy-settings"),
    "antigravity" to KnownAi("Gemini", "Google", "https://support.google.com/gemini/answer/13278892"),
    "gemini" to KnownAi("Gemini", "Google", "https://support.google.com/gemini/answer/13278892"),
    "grok" to KnownAi("Grok", "xAI", "https://x.ai/legal/faq"),
)

/** The driver of Claude is named "claudeAgent" on the wire (goat2-engine-claude). */
private fun driverOf(id: String): String = id.trim().lowercase().let { if (it == "claudeagent") "claude" else it }

/** Finds a provider by driver, by instance such as "codex:work", or by its company. */
private fun knownAi(providerId: String): KnownAi? = when (val id = driverOf(providerId.substringBefore(':'))) {
    "openai" -> KNOWN_AIS["codex"]
    "anthropic" -> KNOWN_AIS["claude"]
    "google" -> KNOWN_AIS["gemini"]
    "xai" -> KNOWN_AIS["grok"]
    else -> KNOWN_AIS[id] ?: KNOWN_AIS.entries.firstOrNull { id.startsWith(it.key + "-") || id.startsWith(it.key + "_") }?.value
}

/** Business plans as Codex and Claude name them (goat2-engine-codex probe/account.rs plan_label, Claude subscriptionType). */
private val OPENAI_BUSINESS = setOf(
    "team", "business", "self_serve_business_usage_based", "self_serve_business_prolite", "ent26", "hc_consumption", "law", "finserv",
    "enterprise", "enterprise_cbp_automation", "enterprise_cbp_usage_based", "edu", "edu_plus", "edu_pro",
)
private val CLAUDE_BUSINESS = setOf("team", "enterprise")

/** Drivers that can run on any key, a free Gemini one included. */
private val MANY_MODEL_DRIVERS = setOf("opencode", "pi", "omo")

/**
 * The phone's own reading, for a computer that sends no ruling. It follows the same policy: an AI whose use of the data cannot be
 * checked gets none, and only a confirmed key or business plan skips the box. A plan nobody named is a personal one.
 */
internal fun aiRecipientOf(provider: ProviderAccountRecord?): AiRecipient {
    if (provider == null) return AiRecipient()
    val driver = driverOf(provider.driver)
    val known = KNOWN_AIS[driver]
    val plan = provider.planTier?.trim()?.lowercase().orEmpty()
    val source = provider.authSource?.trim()?.lowercase().orEmpty()
    val apiKey = source == "byok_api_key"
    val cloud = source == "cloud_iam" && provider.authLabel != null
    val gemini = known?.name == "Gemini"
    val blocked = when {
        gemini && !cloud -> if (apiKey) AiBlockReason.GEMINI_KEY_BILLING else AiBlockReason.ANTIGRAVITY_PERSONAL
        driver == "cursor" || (driver == "grok" && source == "subscription_oauth") -> AiBlockReason.PROVIDER_TRAINING
        driver in MANY_MODEL_DRIVERS -> AiBlockReason.GEMINI_KEY_POSSIBLE
        else -> null
    }
    val branch = when {
        source == "local_offline" -> AiTransferBranch.LOCAL_ONLY
        blocked != null -> AiTransferBranch.BLOCKED
        provider.endpoint != null -> AiTransferBranch.PERSONAL_PLAN_CONFIRM
        cloud && known != null -> AiTransferBranch.COMMERCIAL_OR_API_CONFIRM
        driver == "grok" && apiKey -> AiTransferBranch.COMMERCIAL_OR_API_CONFIRM
        driver == "codex" && (apiKey || plan in OPENAI_BUSINESS) -> AiTransferBranch.COMMERCIAL_OR_API_CONFIRM
        driver == "claude" && (apiKey || plan in CLAUDE_BUSINESS) -> AiTransferBranch.COMMERCIAL_OR_API_CONFIRM
        else -> AiTransferBranch.PERSONAL_PLAN_CONFIRM
    }
    val identity = listOf(driver, provider.instanceId, provider.email, provider.accountKey, source, plan, provider.endpoint)
    return AiRecipient(
        branch = branch,
        blockReason = blocked.takeIf { branch == AiTransferBranch.BLOCKED },
        aiName = known?.name ?: provider.displayName.trim().ifEmpty { null },
        // Data for a model in someone's cloud goes to that cloud. Behind an address of its own nobody here knows who gets it.
        company = when {
            provider.endpoint != null -> null
            cloud -> provider.authLabel
            else -> known?.company
        },
        trainingHelpUrl = known?.helpUrl,
        fingerprint = sha256(identity.joinToString("\u0000") { it.orEmpty() }),
        providerInstanceId = provider.instanceId,
    )
}

/** Only a digest is kept on the phone, never an address or a plan. */
private fun sha256(text: String): String = MessageDigest.getInstance("SHA-256").digest(text.toByteArray()).joinToString("") { "%02x".format(it) }
