package si.goat.mobile.features.git

import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.navigation.GoatThreadRef

/** What a running git action does now (`GitActionProgressEvent`, packages/contracts/src/git.ts:462-515). */
data class GitOperationProgress(
    val phase: GitText? = null,
    val hookName: String? = null,
    /** The last line a hook wrote, or how it ended. */
    val hookLine: GitText? = null,
) {
    /** The state after [event]; an event of a kind this app does not know changes nothing. */
    fun after(event: JSONObject): GitOperationProgress = when (event.optString("kind")) {
        "phase_started" -> GitOperationProgress(phase = phaseLabel(event))
        "hook_started" -> {
            val name = event.text("hookName")
            copy(hookName = name, hookLine = name?.let { GitText.Res(R.string.b22_git_hook_running, it) })
        }
        "hook_output" -> lastLine(event.text("text"))?.let { copy(hookName = event.text("hookName") ?: hookName, hookLine = GitText.Raw(it)) } ?: this
        "hook_finished" -> {
            val name = event.text("hookName") ?: hookName
            val exit = if (event.isNull("exitCode")) null else event.optInt("exitCode")
            if (exit == null || exit == 0 || name == null) copy(hookName = null, hookLine = null)
            else copy(hookName = name, hookLine = GitText.Res(R.string.b22_git_hook_failed, name, exit))
        }
        else -> this
    }

    private fun phaseLabel(event: JSONObject): GitText? = when (event.optString("phase")) {
        "branch" -> GitText.Res(R.string.a8_git_op_creating_branch)
        "commit" -> GitText.Res(R.string.b22_git_phase_commit)
        "push" -> GitText.Res(R.string.b22_git_phase_push)
        "pr" -> GitText.Res(R.string.b22_git_phase_pr)
        else -> event.text("label")?.let(GitText::Raw)
    }

    private companion object {
        /** Colours and cursor moves a hook writes for a terminal. */
        val TERMINAL_CODES = Regex("\u001B(?:\\[[0-?]*[ -/]*[@-~]|\\][^\u0007\u001B]*(?:\u0007|\u001B\\\\)|[@-Z\\\\-_])")
        const val MAX_LINE_CHARS = 200

        fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key).trim().ifEmpty { null }

        fun lastLine(text: String?): String? = text?.replace(TERMINAL_CODES, "")?.split('\n', '\r')
            ?.lastOrNull { it.isNotBlank() }?.trim()?.take(MAX_LINE_CHARS)
    }
}

/** Whether [event] is about the folder [cwd] on the machine that runs the thread [ref]. */
internal fun isProgressOf(event: GitActionProgressEvent, ref: GoatThreadRef, cwd: String): Boolean {
    val (machine, _) = decodeGitSubscriptionThread(ref.environmentId, ref.threadId)
    return event.cwd == cwd && (event.machineNodeId ?: event.environmentId) == machine
}
