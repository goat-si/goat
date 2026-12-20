package si.goat.mobile.features.goatbotfull

import java.security.MessageDigest

/**
 * Proactive Bot domain models mirroring RN `apps/mobile/src/features/goat-bot/proactiveClient.ts`
 * and Rust `ClientFrame::ProactiveAction` (`S3-08`).
 */
enum class GoatBotProactiveSourceKind(val wire: String) {
    REPO("repo"),
    CHANNEL("channel"),
    PROJECT("project"),
}

data class GoatBotProactiveBriefingItem(
    val id: String,
    val title: String,
    val summary: String,
    val source: String = "",
    val causeKey: String? = null,
    val draftId: String? = null,
)

data class GoatBotProactiveBriefing(
    val id: String,
    val title: String,
    val summary: String,
    val createdAtMs: Long,
    val read: Boolean = false,
    val dismissed: Boolean = false,
    val items: List<GoatBotProactiveBriefingItem> = emptyList(),
)

data class GoatBotProactiveDraft(
    val id: String,
    val briefingId: String,
    val platform: String,
    val connectionId: String,
    val channelId: String,
    val channelName: String,
    val threadTs: String? = null,
    val authorLabel: String,
    val sourceExcerpt: String,
    val draftText: String,
    val status: String,
    val errorMessage: String? = null,
    val createdAtMs: Long,
)

data class GoatBotProactiveDraftChallenge(
    val draftId: String,
    val approvalNonce: String,
    val expiresAtMs: Long,
    val channelId: String,
    val threadTs: String? = null,
)

data class GoatBotProactiveState(
    val briefings: List<GoatBotProactiveBriefing> = emptyList(),
    val drafts: List<GoatBotProactiveDraft> = emptyList(),
    val lastOutcome: String? = null,
)

internal fun sha256HexUtf8(text: String): String {
    val digest = MessageDigest.getInstance("SHA-256").digest(text.toByteArray(Charsets.UTF_8))
    return digest.joinToString("") { "%02x".format(it) }
}
