package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale
import org.json.JSONObject
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Provider-reported auto-review outcome on a turn item (`TurnItem.nativeItemRef.autoReview`).
 * Display-only: never grants tool permission. Unknown values parse as null (`PHIL-02` silent default).
 */
internal enum class ThreadAutoReviewDecision(val sourceLabel: String) {
    APPROVED("Auto-approved"),
    ESCALATED("Sent for review"),
    DENIED("Auto-denied"),
}

/** Parses `item.nativeItemRef.autoReview`, accepting only `"approved"`, `"escalated"`, `"denied"`. */
internal fun parseAutoReviewDecision(item: JSONObject): ThreadAutoReviewDecision? {
    val nativeRef = item.optJSONObject("nativeItemRef") ?: return null
    if (nativeRef.isNull("autoReview")) return null
    return when (nativeRef.optString("autoReview", "").trim()) {
        "approved" -> ThreadAutoReviewDecision.APPROVED
        "escalated" -> ThreadAutoReviewDecision.ESCALATED
        "denied" -> ThreadAutoReviewDecision.DENIED
        else -> null
    }
}

/**
 * Captures the wire fields needed to re-evaluate `autoReviewActive` when the machine's `providers`
 * list arrives after `cards`, without retaining raw card JSON.
 */
internal data class CardAutoReviewFacts(
    val explicit: Boolean?,
    val runtimeMode: String?,
    val providerInstanceId: String?,
    val engineRefDriver: String?,
    val isFenced: Boolean,
) {
    fun resolve(resolvedDriver: String? = null): Boolean {
        if (isFenced) return false
        if (explicit != null) return explicit
        if (!runtimeMode.equals("auto", ignoreCase = true)) return false
        val effective = resolvedDriver?.trim()?.ifEmpty { null } ?: engineRefDriver
        return effective?.equals("codex", ignoreCase = true) == true
    }

    companion object {
        fun from(card: JSONObject): CardAutoReviewFacts {
            val engine = card.optJSONObject("engine")
            val instanceId = engine?.nonNullString("providerInstanceId")
                ?: engine?.optJSONObject("modelSelection")?.nonNullString("instanceId")
            return CardAutoReviewFacts(
                explicit = parseExplicitAutoReviewSignal(card, engine),
                runtimeMode = engine?.nonNullString("runtimeMode")
                    ?: card.nonNullString("runtimeMode")
                    ?: card.nonNullString("runtime_mode"),
                providerInstanceId = instanceId,
                engineRefDriver = parseEngineRefDriver(card),
                isFenced = card.optJSONObject("fenced") != null,
            )
        }
    }
}

/**
 * Extracts canonical `card.engineRef.driver` (`card.rs:157-159`), supporting both plain string
 * drivers (`"codex"`, `"pi"`, `"antigravity"`) and tagged ACP objects (`{"acpRegistry": {"agentId": "..."}}`).
 * Never inspects `providerInstanceId`.
 */
internal fun parseEngineRefDriver(card: JSONObject): String? {
    val ref = card.optJSONObject("engineRef") ?: return null
    val raw = ref.nonNullOpt("driver") ?: return null
    return when (raw) {
        is String -> raw.trim().ifEmpty { null }
        is JSONObject -> raw.optJSONObject("acpRegistry")?.nonNullString("agentId")
        else -> null
    }
}

private fun parseExplicitAutoReviewSignal(card: JSONObject, engine: JSONObject?): Boolean? {
    val explicit = card.nonNullOpt("autoReview")
        ?: card.nonNullOpt("auto_review")
        ?: engine?.nonNullOpt("autoReview")
        ?: engine?.nonNullOpt("auto_review")
    if (explicit != null) {
        return when (explicit) {
            is Boolean -> explicit
            is String -> explicit.trim().lowercase(Locale.ROOT) in ACTIVE_TOKENS
            is JSONObject -> when {
                explicit.has("active") && !explicit.isNull("active") -> explicit.optBoolean("active", false)
                explicit.has("enabled") && !explicit.isNull("enabled") -> explicit.optBoolean("enabled", false)
                else -> false
            }
            else -> false
        }
    }
    val reviewer = card.nonNullString("approvalsReviewer")
        ?: card.nonNullString("approvals_reviewer")
        ?: engine?.nonNullString("approvalsReviewer")
        ?: engine?.nonNullString("approvals_reviewer")
    if (reviewer != null) {
        val norm = reviewer.trim().lowercase(Locale.ROOT)
        return norm == "auto_review" || norm == "autoreview"
    }
    return null
}

/**
 * Detects whether a wire `ThreadCard` reports auto-review active (1:1 with `goat2-client-core::ingest::parser_cards`
 * and iOS `ThreadAutoReviewCardDetector`).
 *
 * Strict resolution priority:
 * 1. Explicit host signal (`autoReview` / `auto_review` / `approvalsReviewer == "auto_review"`).
 * 2. At `runtimeMode == "auto"`, resolved engine driver in order: [resolvedDriver] (from machine provider list)
 *    > `engineRef.driver`. Only `"codex"` enables an auto-review subagent at `runtimeMode == "auto"`.
 *    Unknown drivers always return `false` (never substring-matched against `providerInstanceId`, never default `true`).
 */
internal fun isCardAutoReviewActive(card: JSONObject, resolvedDriver: String? = null): Boolean =
    CardAutoReviewFacts.from(card).copy(isFenced = false).resolve(resolvedDriver)

private val ACTIVE_TOKENS = setOf("true", "active", "enabled", "on", "auto_review", "autoreview")

private fun JSONObject.nonNullOpt(key: String): Any? =
    if (has(key) && !isNull(key)) opt(key) else null

private fun JSONObject.nonNullString(key: String): String? =
    if (has(key) && !isNull(key)) optString(key, "").trim().ifEmpty { null } else null

/**
 * Subtle tactile monochrome auto-review badge (`PHIL-01..07`, `INV-01`, `INV-07`).
 * Uses 6dp corner radius, 0.5dp hairline rim, neutral monochrome ink, and 12sp SemiBold floor (>= 600 for Korean).
 */
@Composable
internal fun ThreadAutoReviewBadge(
    decision: ThreadAutoReviewDecision? = null,
    active: Boolean = false,
    colors: GoatColorTokens = GoatTheme.colors,
    modifier: Modifier = Modifier,
) {
    val sourceText = decision?.sourceLabel ?: if (active) "Auto review" else return
    val label = appCopy().phrase(sourceText)
    Surface(
        modifier = modifier.semantics(mergeDescendants = true) { contentDescription = label },
        shape = RoundedCornerShape(6.dp),
        color = colors.groupedCard,
        border = BorderStroke(0.5.dp, colors.border),
    ) {
        Text(
            text = label,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            fontWeight = FontWeight.SemiBold,
            color = colors.foregroundMuted,
            maxLines = 1,
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
        )
    }
}
