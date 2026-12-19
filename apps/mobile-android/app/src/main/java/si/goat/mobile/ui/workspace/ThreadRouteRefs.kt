package si.goat.mobile.ui.workspace

import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.navigation.GoatThreadRef

/** RN thread routes name the machine; the native list rows pass only the thread id. */
internal fun threadRefFor(threadId: String, snapshot: WorkspaceSnapshot): GoatThreadRef =
    GoatThreadRef(
        environmentId = snapshot.threads.firstOrNull { it.id == threadId }?.environmentId.orEmpty(),
        threadId = threadId,
    )

