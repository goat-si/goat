package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

/**
 * Canonical session-cleared divider helpers and composable matching RN
 * `apps/mobile/src/components/SessionClearedDividerRow.tsx` and
 * `packages/client-runtime/src/goat2/threadProjection.ts:1648-1655`.
 */
object GoatBotSessionCleared {
    const val PREFIX = "session_cleared:"
    const val BOT_RESET_REASON = "bot_session_reset"
    const val USER_CLEAR_REASON = "user_clear"
    const val BOT_RESET_PREFIX = "session_cleared:bot_session_reset:"
    const val LABEL_BOT_SESSION_RESET = "Bot session reset"
    const val LABEL_CONTEXT_CLEARED = "Context cleared"

    fun isSessionClearedEntryId(id: String): Boolean = id.startsWith(PREFIX)

    fun isBotSessionResetEntryId(id: String): Boolean = id.startsWith(BOT_RESET_PREFIX)

    fun dividerLabel(entryId: String): String =
        if (isBotSessionResetEntryId(entryId)) LABEL_BOT_SESSION_RESET else LABEL_CONTEXT_CLEARED

    fun entryId(reason: String, seq: Long): String {
        val normalized = if (reason.equals(BOT_RESET_REASON, ignoreCase = true)) {
            BOT_RESET_REASON
        } else {
            USER_CLEAR_REASON
        }
        return "$PREFIX$normalized:$seq"
    }

    /**
     * Extracts wire `session.cleared` log lines from a `read_page` JSON array so bot transcripts
     * always project session-reset dividers at their exact `seq` position.
     */
    fun parseSessionClearedLines(lines: JSONArray?, fallbackTimestampMs: Long = 0L): List<ThreadFeedItem> {
        if (lines == null || lines.length() == 0) return emptyList()
        return buildList {
            for (i in 0 until lines.length()) {
                val obj = lines.optJSONObject(i) ?: continue
                if (!obj.optString("type").equals("session.cleared", ignoreCase = true)) continue
                val seq = obj.optLong("seq", 0L).takeIf { it > 0L } ?: (i.toLong() + 1L)
                val reason = obj.optString("reason").trim().ifEmpty { USER_CLEAR_REASON }
                val id = entryId(reason, seq)
                val tsMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optString("at"))
                    ?: obj.optLong("createdAtMs", 0L).takeIf { it > 0L }
                    ?: fallbackTimestampMs.takeIf { it > 0L }
                add(
                    ThreadFeedItem(
                        id = id,
                        kind = ThreadMessageKind.SYSTEM,
                        authorLabel = "System",
                        body = dividerLabel(id),
                        timestampLabel = if (tsMs != null && tsMs > 0L) {
                            LiveGoatCoreClientProjections.formatRelativeTime(tsMs)
                        } else {
                            "now"
                        },
                        createdAtEpochMs = tsMs,
                        seq = seq,
                    ),
                )
            }
        }
    }

    /**
     * Parses the host's `clear_session` RPC response (`SessionClearedResult`) into a
     * [ThreadFeedItem] divider marker so the UI shows the divider immediately on reset.
     */
    fun parseClearSessionRpcResult(
        rawJson: String,
        fallbackSeq: Long,
        fallbackTimestampMs: Long,
    ): ThreadFeedItem {
        val root = runCatching { JSONObject(rawJson) }.getOrNull()
        val payload = root?.optJSONObject("sessionCleared")
            ?: root?.optJSONObject("value")?.optJSONObject("sessionCleared")
            ?: root
        val seq = payload?.optLong("seq", 0L)?.takeIf { it > 0L } ?: fallbackSeq.coerceAtLeast(1L)
        val reason = payload?.optString("reason")?.trim()?.takeIf { it.isNotEmpty() } ?: BOT_RESET_REASON
        val id = entryId(reason, seq)
        return ThreadFeedItem(
            id = id,
            kind = ThreadMessageKind.SYSTEM,
            authorLabel = "System",
            body = dividerLabel(id),
            timestampLabel = if (fallbackTimestampMs > 0L) {
                LiveGoatCoreClientProjections.formatRelativeTime(fallbackTimestampMs)
            } else {
                "now"
            },
            createdAtEpochMs = fallbackTimestampMs.takeIf { it > 0L },
            seq = seq,
        )
    }
}

/**
 * Centered horizontal divider for `session_cleared:*` transcript entries matching RN
 * `SessionClearedDividerRow.tsx` (`Bot session reset` vs `Context cleared`).
 */
@Composable
internal fun GoatBotSessionClearedDividerRow(
    entryId: String,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val label = GoatBotSessionCleared.dividerLabel(entryId)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp, vertical = 10.dp)
            .testTag("goat-bot-session-cleared-divider")
            .semantics(mergeDescendants = true) { contentDescription = label },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        HorizontalDivider(
            modifier = Modifier.weight(1f),
            thickness = GoatTokens.BorderWidth,
            color = colors.border,
        )
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.Refresh,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(12.dp),
            )
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        HorizontalDivider(
            modifier = Modifier.weight(1f),
            thickness = GoatTokens.BorderWidth,
            color = colors.border,
        )
    }
}
