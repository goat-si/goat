package si.goat.mobile.features.settings.appearance

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.UUID
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.SettingsLiveSubscriptionStore
import si.goat.mobile.features.settings.pages.ComputerThemeChoice
import si.goat.mobile.features.settings.scheduledtasks.taskInstantMs

/** A look an agent put on the computer that the person has not answered yet (appearance.rs AppearanceThemeReview). */
internal data class AgentThemeReview(val generation: Long, val expiresAtMs: Long, val themeName: String?) {
    /** Whole seconds until the computer puts the previous look back, 0 to 15 (RN HostAppearanceBridge.tsx:19-22). */
    fun secondsLeft(nowMs: Long): Int = ((expiresAtMs - nowMs + 999L) / 1000L).coerceIn(0L, 15L).toInt()

    companion object {
        fun from(appearance: JSONObject?): AgentThemeReview? {
            val review = appearance?.optJSONObject("themeReview") ?: return null
            val generation = (review.opt("generation") as? Number)?.toLong() ?: return null
            val expiresAt = taskInstantMs(review.optString("expiresAt")) ?: return null
            val theme = appearance.optJSONObject("environmentTheme")
            val applied = review.optJSONObject("applied")?.optString("themeId").orEmpty()
            val name = theme?.takeIf { applied.isNotEmpty() && it.optString("id") == applied }?.optString("label")
            return AgentThemeReview(generation, expiresAt, name?.takeIf { it.isNotBlank() })
        }
    }
}

/** Sends the person's answer. A stale generation changes nothing on the computer. */
internal suspend fun answerAgentThemeReview(rpc: LiveViewHostRpc, environmentId: String, review: AgentThemeReview, keep: Boolean): Boolean {
    val action = JSONObject().put("kind", if (keep) "keep" else "revert").put("generation", review.generation)
    val result = rpc.performLiveViewRpc(
        environmentId = environmentId,
        method = "update_appearance",
        params = JSONObject().put("themeAction", action),
        clientRequestId = "crq-${UUID.randomUUID()}",
    )
    return result is CoreValueResult.Success
}

/**
 * Keep or Undo for a look an agent just applied to the active computer, until the computer's own deadline
 * (RN HostAppearanceBridge.tsx). It draws nothing without a review, so the app root mounts it once above the navigation.
 */
@Composable
fun AgentThemeReviewHost(client: GoatCoreClient, modifier: Modifier = Modifier) {
    val rpc = client as? LiveViewHostRpc ?: return
    val follow by ComputerThemeChoice.follow.collectAsStateWithLifecycle()
    val computer by remember(client) {
        client.workspace.map { ws -> ws.hosts.firstOrNull { it.isActive && it.isOnline }?.id }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(null)
    val appearances by SettingsLiveSubscriptionStore.appearanceByEnv.collectAsStateWithLifecycle()
    val environmentId = computer ?: return
    // A phone that keeps its own theme never showed the look, so it has nothing to ask.
    if (follow != true) return
    val appearance = appearances[environmentId]
    val review = remember(appearance) { AgentThemeReview.from(appearance) } ?: return

    var answered by remember(environmentId, review.generation) { mutableStateOf(false) }
    var sending by remember(environmentId, review.generation) { mutableStateOf(false) }
    var failed by remember(environmentId, review.generation) { mutableStateOf(false) }
    var now by remember(review) { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(review) {
        while (review.secondsLeft(now) > 0) {
            delay(500L)
            now = System.currentTimeMillis()
        }
    }
    val seconds = review.secondsLeft(now)
    if (answered || seconds <= 0) return

    val scope = rememberCoroutineScope()
    val answer: (Boolean) -> Unit = { keep ->
        if (!sending) {
            sending = true
            scope.launch {
                try {
                    answered = answerAgentThemeReview(rpc, environmentId, review, keep)
                    failed = !answered
                } finally {
                    sending = false
                }
            }
        }
    }
    AgentThemeReviewBanner(review.themeName, seconds, sending, failed, onKeep = { answer(true) }, onUndo = { answer(false) }, modifier = modifier)
}

@Composable
internal fun AgentThemeReviewBanner(
    themeName: String?,
    secondsLeft: Int,
    sending: Boolean,
    failed: Boolean,
    onKeep: () -> Unit,
    onUndo: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier.statusBarsPadding().padding(horizontal = 12.dp, vertical = 8.dp).fillMaxWidth(),
        shape = RoundedCornerShape(GoatRadius.InsetSection),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Row(
            Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                // Only the question is announced. The countdown would interrupt TalkBack every second.
                Text(
                    stringResource(R.string.b22_theme_review_title),
                    Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    style = MaterialTheme.typography.titleSmall,
                    color = colors.foreground,
                )
                Text(
                    stringResource(
                        R.string.b22_theme_review_detail, themeName ?: stringResource(R.string.b22_theme_review_layout), secondsLeft.toString(),
                    ),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                if (failed) {
                    Text(stringResource(R.string.b22_theme_review_failed), style = MaterialTheme.typography.bodySmall, color = colors.danger)
                }
            }
            OutlinedButton(onClick = onUndo, enabled = !sending, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                Text(stringResource(R.string.b22_theme_review_undo), color = colors.foreground)
            }
            Button(
                onClick = onKeep,
                enabled = !sending,
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) { Text(stringResource(R.string.b22_theme_review_keep)) }
        }
    }
}
