package si.goat.mobile.features.prs.detail

import java.util.Locale
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.hostCallNotAttached
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.data.PullRequestForgeActionKind
import si.goat.mobile.features.prs.data.PullRequestRefreshSignals

/** Asks before an action of the overview that is bound to the head (re-runs, merge queue) and then sends it. */
internal class PullRequestForgeActionRunner(
    private val state: MutableStateFlow<PullRequestDetailUiState>,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher,
) {
    /** Nothing happens when [kind] does not apply any more. The action keeps the head that was on screen here. */
    fun request(kind: PullRequestForgeActionKind, locale: Locale) = state.update { cur ->
        val pr = cur.detail
        if (pr == null || cur.actionBusy || kind !in cur.forgeActions) cur
        else cur.copy(pendingForgeAction = PullRequestForgeActionStrings.confirmation(pr, kind, locale))
    }

    fun confirm(locale: Locale) {
        val pending = state.value.pendingForgeAction ?: return
        if (state.value.actionBusy) return
        state.update { it.copy(pendingForgeAction = null, actionBusy = true) }
        scope.launch(dispatcher) {
            try {
                val target = state.value.target
                // A route opened from a link may not carry the host the pull request is on.
                val ref = target.ref.let { it.copy(host = it.host ?: changeRequestHost(state.value.detail?.url)) }
                val result = pullRequestForgeCallsFor(coreClient)?.runAction(ref, pending.action) ?: hostCallNotAttached()
                if (result is CoreValueResult.Failure) {
                    val message = result.message.ifBlank { PullRequestForgeActionStrings.tryAgain(locale) }
                    state.update { it.copy(alert = PullRequestAlert(PullRequestForgeActionStrings.actionFailed(locale), message)) }
                }
                // Also after a failure: the queue or the head may have moved, which is what the computer refused.
                coreClient.invalidatePullRequests(target.environmentId, target.ref)
                PullRequestRefreshSignals.changed(target)
            } finally {
                state.update { it.copy(actionBusy = false) }
            }
        }
    }
}
