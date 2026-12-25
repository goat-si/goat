package si.goat.mobile.features.threads.newtask

import java.util.UUID
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult

/** What `start_thread` is told about the place of a thread. Without [projectId] and [cwd] the host uses its default folder. */
internal data class NewTaskStartPlace(val projectId: String?, val cwd: String?)

/**
 * Turns a draft's project into the fields of `start_thread`. No project and Folder path have an id that only this app
 * knows (`goat2-folder:<path>`), which the host refuses with "no project". It also opens `cwd` as it is written, so a
 * folder below "~" is looked up on the computer first.
 */
internal class LiveNewTaskStartFolder(private val runtime: LiveGoatCoreClientRuntime) {
    suspend fun place(transportEnv: String?, isRelayed: Boolean, projectId: String, folder: String): CoreValueResult<NewTaskStartPlace> {
        val project = projectId.trim().takeIf { it.isNotEmpty() && !isStartLocationId(it) }
        val path = folder.trim().ifEmpty { startLocationPath(projectId).orEmpty() }
        if (path.isEmpty() || path == "." || isHomeFolder(path)) return CoreValueResult.Success(NewTaskStartPlace(project, null))
        if (!isBelowHome(path)) return CoreValueResult.Success(NewTaskStartPlace(project, path))
        // A phone may not list the folders of a relayed computer, and "~" on the relaying one is another folder.
        if (isRelayed) return CoreValueResult.Failure("GOAT cannot look up $path on a computer reached through another one. Choose the folder by its full path.")
        val params = JSONObject().put("partialPath", browsePath(path))
        return when (val res = runtime.performCanonicalRpc(transportEnv, "browse_directory", params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> when {
                // Without the code: nothing was started, so the outcome of the start is known.
                res.isUnavailable -> CoreValueResult.Failure(res.message, isUnavailable = true)
                res.errorCode == "not_found" -> CoreValueResult.Failure("The folder $path does not exist on this computer. Choose another folder.")
                else -> unreadable(path)
            }
            is CoreValueResult.Success -> {
                val full = canonicalFolder(parseDirectoryBrowse(res.value, path).currentDir) ?: return unreadable(path)
                CoreValueResult.Success(NewTaskStartPlace(project, full))
            }
        }
    }

    /** A start saved before it was sent, possibly by a version that named folders as projects. The rest stays word for word. */
    suspend fun corrected(saved: JSONObject, transportEnv: String?, isRelayed: Boolean): CoreValueResult<JSONObject> {
        val projectId = saved.optString("projectId")
        val cwd = saved.optString("cwd")
        if (!isStartLocationId(projectId) && !isHomeFolder(cwd) && !isBelowHome(cwd)) return CoreValueResult.Success(saved)
        return when (val place = place(transportEnv, isRelayed, projectId, cwd)) {
            is CoreValueResult.Failure -> place
            is CoreValueResult.Success -> CoreValueResult.Success(saved.putPlace(place.value))
        }
    }

    private fun unreadable(path: String) =
        CoreValueResult.Failure("The folder $path could not be opened on this computer. Choose another folder.")
}

internal fun JSONObject.putPlace(place: NewTaskStartPlace): JSONObject = apply {
    if (place.projectId == null) remove("projectId") else put("projectId", place.projectId)
    if (place.cwd == null) remove("cwd") else put("cwd", place.cwd)
}

private fun isHomeFolder(path: String) = path.trim().trimEnd('/', '\\') == NO_PROJECT_ROOT

private fun isBelowHome(path: String) = path.trim().let { it.startsWith("~/") || it.startsWith("~\\") } && !isHomeFolder(path)

/** The full path a host answered with, or null for one this app could not start a thread in. */
internal fun canonicalFolder(path: String): String? =
    (normalizeStartFolderPath(path) as? FolderPathResult.Valid)?.path?.takeUnless { it.startsWith(NO_PROJECT_ROOT) }
