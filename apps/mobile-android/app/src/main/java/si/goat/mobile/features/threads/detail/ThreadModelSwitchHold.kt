package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.threads.ComposerSelection

/**
 * A model of another provider or account picked while a turn runs. The computer would stop the turn to switch, so the pick
 * waits for the turn to end unless the person asks for it now (web `ModelChip.tsx` and `providers/lock.ts`).
 */
internal class ThreadModelSwitchHold(
    scope: CoroutineScope,
    isRunning: Flow<Boolean>,
    private val apply: (ComposerSelection) -> Unit,
) {
    private val held = MutableStateFlow<ComposerSelection?>(null)
    val pending: StateFlow<ComposerSelection?> = held.asStateFlow()

    init {
        scope.launch {
            combine(isRunning, held) { running, pick -> pick.takeUnless { running } }.distinctUntilChanged().collect { if (it != null) release(it) }
        }
    }

    /** True when [next] has to wait. Another model replaces one that waits; another effort or mode does not. */
    fun holds(next: ComposerSelection, current: ComposerSelection, isRunning: Boolean): Boolean {
        val waits = isRunning && changesProvider(current, next)
        if (waits) held.value = next else if (next.modelId != current.modelId || changesProvider(current, next)) held.value = null
        return waits
    }

    fun switchNow() { held.value?.let(::release) }

    fun cancel() { held.value = null }

    private fun release(pick: ComposerSelection) { if (held.compareAndSet(pick, null)) apply(pick) }

    companion object {
        fun changesProvider(current: ComposerSelection, next: ComposerSelection): Boolean {
            val from = current.providerInstanceId.orEmpty().trim()
            val to = next.providerInstanceId.orEmpty().trim()
            return from.isNotEmpty() && to.isNotEmpty() && from != to
        }
    }
}

/** Says that the picked model waits, and offers it now at the price of the running turn. */
@Composable
internal fun ThreadModelSwitchHoldNotice(hold: ThreadModelSwitchHold) {
    val pending by hold.pending.collectAsStateWithLifecycle()
    val pick = pending ?: return
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = GoatLayout.ScreenHorizontalPadding, vertical = 4.dp)
            .semantics { liveRegion = LiveRegionMode.Polite }.testTag("thread-model-switch-hold"),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            stringResource(R.string.b25_model_switch_waits, pick.modelLabel), style = GoatType.Caption, color = GoatTheme.colors.foregroundMuted,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            GoatPillButton(text = stringResource(R.string.b25_model_switch_now), onClick = hold::switchNow)
            GoatPillButton(text = stringResource(R.string.b25_model_switch_cancel), onClick = hold::cancel)
        }
    }
}
