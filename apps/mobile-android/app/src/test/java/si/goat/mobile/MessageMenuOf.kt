package si.goat.mobile

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadMessageActionTarget
import si.goat.mobile.features.threads.detail.ThreadMessageMenu
import si.goat.mobile.features.threads.detail.ThreadMessageMenuDialogs
import si.goat.mobile.features.threads.detail.ThreadMessageMenuState
import si.goat.mobile.features.threads.detail.ThreadReadAloud

/** The open "..." menu of [target], with what the feed keeps for it. */
@Composable
internal fun MessageMenuOf(
    target: ThreadMessageActionTarget,
    actions: ThreadFeedActions,
    onCopy: (String, String) -> Unit,
    reader: ThreadReadAloud = ThreadReadAloud.of(LocalContext.current),
) {
    val state = remember { ThreadMessageMenuState().apply { this.target = target } }
    ThreadMessageMenu(state, target.key, actions, onCopy, reader)
    ThreadMessageMenuDialogs(state, actions, reader)
}
