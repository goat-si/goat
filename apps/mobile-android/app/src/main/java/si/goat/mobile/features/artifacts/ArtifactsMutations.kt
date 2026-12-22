package si.goat.mobile.features.artifacts

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult

/**
 * Mutation flows for [ArtifactsController] (pin, rename, star, delete, restore, create, update,
 * promote), mirroring RN `ScopedArtifacts` (ArtifactsBrowser.tsx:406-524) with openSeq guards.
 */
private inline fun ArtifactsController.updateActionState(owner: Int, crossinline change: (ArtifactsUiState) -> ArtifactsUiState) {
    if (owner == currentOpenSeq()) mutableState.update { change(it) }
}

private suspend inline fun <T> safeArtifactCall(crossinline call: suspend () -> HostCallResult<T>): HostCallResult<T> =
    try {
        call()
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        HostCallResult.Failure(HostCallError(code = "internal", message = e.message))
    }

internal suspend fun ArtifactsController.runTogglePin(
    state: ArtifactViewerState,
    version: Int,
    pinned: Boolean,
) {
    mutableState.update { prev ->
        prev.viewer?.let { prev.copy(actionError = null, viewer = it.copy(pinBusy = true, pinMessage = null)) } ?: prev
    }
    val seq = currentOpenSeq()
    val id = state.artifact.artifactId
    try {
        val result = safeArtifactCall { host.setArtifactPinned(environmentId, id, version, pinned) }
        if (stopOnWriteDenial(result)) return
        when (result) {
            is HostCallResult.Success -> {
                val updated = result.value.artifact
                withCacheIo {
                    cache.writeDetail(result.value, now = nowMs())
                    cache.readList()?.let { list ->
                        cache.writeList(list.value.map { if (it.artifactId == id) updated else it }, now = nowMs())
                    }
                }
                notePinned(result.value)
                mutableState.update { prev ->
                    val nextList = (prev.list as? ArtifactListState.Ready)
                        ?.let { it.copy(records = it.records.map { r -> if (r.artifactId == id) updated else r }) }
                        ?: prev.list
                    val nextViewer = prev.viewer?.let { v ->
                        if (v.artifact.artifactId != id || currentOpenSeq() != seq) v
                        else v.copy(artifact = updated, detail = result.value, detailSource = ArtifactSource.Live, pinBusy = false)
                    }
                    prev.copy(list = nextList, viewer = nextViewer)
                }
            }
            is HostCallResult.Failure -> {
                val message = if (result.error.isPinLimit) artifactPinLimitErrorMessage(strings)
                else result.error.displayMessage ?: strings.pinChangeFailed()
                mutableState.update { prev ->
                    val v = prev.viewer
                    if (v == null || v.artifact.artifactId != id || currentOpenSeq() != seq) prev
                    else prev.copy(actionError = message, viewer = v.copy(pinBusy = false, pinMessage = message))
                }
            }
        }
    } finally {
        mutableState.update { prev ->
            val v = prev.viewer
            if (v == null || v.artifact.artifactId != id || currentOpenSeq() != seq || !v.pinBusy) prev
            else prev.copy(viewer = v.copy(pinBusy = false))
        }
    }
}

internal suspend fun ArtifactsController.runRename(state: ArtifactViewerState, title: String) {
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val owner = currentOpenSeq()
    try {
        val result = safeArtifactCall { host.renameArtifact(environmentId, state.artifact.artifactId, title) }
        if (stopOnWriteDenial(result)) return
        updateActionState(owner) { it.copy(actionBusy = false) }
        when (result) {
            is HostCallResult.Success -> {
                withCacheIo { cache.writeDetail(result.value, now = nowMs()) }
                updateRecord(result.value.artifact)
                mutableState.update { prev ->
                    val nextViewer = prev.viewer?.let { v ->
                        if (v.artifact.artifactId == state.artifact.artifactId) v.copy(detail = result.value) else v
                    }
                    prev.copy(viewer = nextViewer)
                }
                updateActionState(owner) { it.copy(renameOpen = false) }
            }
            is HostCallResult.Failure -> updateActionState(owner) {
                it.copy(actionError = result.error.displayMessage ?: strings.renameFailed())
            }
        }
    } finally {
        updateActionState(owner) { it.copy(actionBusy = false) }
    }
}

internal suspend fun ArtifactsController.runStar(state: ArtifactViewerState) {
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val owner = currentOpenSeq()
    try {
        val result = safeArtifactCall { host.setArtifactStarred(environmentId, state.artifact.artifactId, !state.artifact.starred) }
        if (stopOnWriteDenial(result)) return
        updateActionState(owner) { it.copy(actionBusy = false) }
        when (result) {
            is HostCallResult.Success -> {
                withCacheIo { cache.writeDetail(result.value, now = nowMs()) }
                updateRecord(result.value.artifact)
            }
            is HostCallResult.Failure -> updateActionState(owner) {
                it.copy(actionError = result.error.displayMessage ?: strings.starChangeFailed())
            }
        }
    } finally {
        updateActionState(owner) { it.copy(actionBusy = false) }
    }
}

internal suspend fun ArtifactsController.runDelete(state: ArtifactViewerState, onDeleted: () -> Unit) {
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val seq = currentOpenSeq()
    try {
        val result = safeArtifactCall { host.deleteArtifact(environmentId, state.artifact.artifactId, state.artifact.latestVersion) }
        if (stopOnWriteDenial(result)) return
        when (result) {
            is HostCallResult.Success -> {
                withCacheIo { cache.remove(state.artifact.artifactId) }
                ArtifactNoticeStore.setNotice(strings.deletedNotice())
                val stale = seq != currentOpenSeq()
                mutableState.update { prev ->
                    val nextList = (prev.list as? ArtifactListState.Ready)
                        ?.let { it.copy(records = it.records.filter { r -> r.artifactId != state.artifact.artifactId }) }
                        ?: prev.list
                    if (stale) prev.copy(list = nextList)
                    else prev.copy(actionBusy = false, list = nextList, sheet = null, confirmDelete = false, viewer = null)
                }
                if (!stale) {
                    bumpReadSeq()
                    onDeleted()
                }
            }
            is HostCallResult.Failure -> if (seq == currentOpenSeq()) {
                mutableState.update { it.copy(actionBusy = false, actionError = result.error.displayMessage ?: strings.deleteFailed()) }
            }
        }
    } finally {
        updateActionState(seq) { it.copy(actionBusy = false) }
    }
}

internal suspend fun ArtifactsController.runRestore(
    state: ArtifactViewerState,
    version: Int,
    connected: Boolean,
) = runVersionWriteMutation(
    artifactId = state.artifact.artifactId,
    connected = connected,
    fallbackError = strings.restoreFailed(),
) {
    host.restoreArtifactVersion(environmentId, state.artifact.artifactId, version, state.artifact.latestVersion)
}

internal suspend fun ArtifactsController.runUpdate(
    state: ArtifactViewerState,
    text: String,
    connected: Boolean,
) {
    val parityHost = host as? ArtifactParityHost ?: run {
        updateActionState(currentOpenSeq()) { it.copy(actionError = "Artifact editing is not attached.") }
        return
    }
    runVersionWriteMutation(
        artifactId = state.artifact.artifactId,
        connected = connected,
        fallbackError = "Could not update artifact.",
    ) {
        parityHost.updateArtifact(environmentId, state.artifact.artifactId, state.artifact.latestVersion, text)
    }
}

private suspend fun ArtifactsController.runVersionWriteMutation(
    artifactId: String,
    connected: Boolean,
    fallbackError: String,
    call: suspend () -> HostCallResult<ArtifactWrite>,
) {
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val owner = currentOpenSeq()
    try {
        val result = safeArtifactCall(call)
        if (stopOnWriteDenial(result)) return
        updateActionState(owner) { it.copy(actionBusy = false) }
        when (result) {
            is HostCallResult.Success -> {
                updateRecord(result.value.artifact)
                val detailResult = safeArtifactCall { host.getArtifact(environmentId, artifactId) }
                if (stopOnDenial(detailResult)) return
                when (detailResult) {
                    is HostCallResult.Success -> {
                        withCacheIo { cache.writeDetail(detailResult.value, now = nowMs()) }
                        if (owner == currentOpenSeq()) {
                            showVersionInternal(result.value.artifact, detailResult.value, result.value.version.version, connected)
                        }
                    }
                    is HostCallResult.Failure -> updateActionState(owner) {
                        it.copy(actionError = detailResult.error.displayMessage ?: strings.versionsLoadFailed())
                    }
                }
            }
            is HostCallResult.Failure -> updateActionState(owner) {
                val msg = if (result.error.isVersionConflict) strings.versionConflict()
                else result.error.displayMessage ?: fallbackError
                it.copy(actionError = msg)
            }
        }
    } finally {
        updateActionState(owner) { it.copy(actionBusy = false) }
    }
}

internal suspend fun ArtifactsController.runCreate(
    title: String,
    kind: String,
    text: String,
    threadId: String?,
    projectId: String?,
    connected: Boolean,
    onCreated: ((ArtifactRecord) -> Unit)?,
) = runListInsertMutation(
    unattachedError = "Artifact creation is not attached.",
    fallbackError = "Could not create artifact.",
    connected = connected,
    onSuccess = onCreated,
) { it.createArtifact(environmentId, title, kind, text, threadId, projectId) }

internal suspend fun ArtifactsController.runPromote(
    threadId: String,
    path: String,
    title: String?,
    kind: String?,
    onPromoted: ((ArtifactRecord) -> Unit)?,
) = runListInsertMutation(
    unattachedError = "Artifact promotion is not attached.",
    fallbackError = "Could not promote file to artifact.",
    connected = true,
    onSuccess = onPromoted,
) { it.promoteArtifact(environmentId, threadId, path, title, kind) }

private suspend fun ArtifactsController.runListInsertMutation(
    unattachedError: String,
    fallbackError: String,
    connected: Boolean,
    onSuccess: ((ArtifactRecord) -> Unit)?,
    call: suspend (ArtifactParityHost) -> HostCallResult<ArtifactWrite>,
) {
    val owner = currentOpenSeq()
    val parityHost = host as? ArtifactParityHost ?: run {
        updateActionState(owner) { it.copy(actionError = unattachedError) }
        return
    }
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    try {
        val result = safeArtifactCall { call(parityHost) }
        // NOTE: `artifact_create` / `artifact_promote` can be refused as `LocalUiOnly` on phone sessions;
        // never call `stopOnDenial` (which wipes the offline cache and transitions mounted screens to Denied).
        if (!cache.current()) return
        updateActionState(owner) { it.copy(actionBusy = false) }
        when (result) {
            is HostCallResult.Success -> {
                val record = result.value.artifact
                withCacheIo {
                    cache.readList()?.let { cached ->
                        cache.writeList(listOf(record) + cached.value.filterNot { it.artifactId == record.artifactId }, now = nowMs())
                    }
                }
                mutableState.update { prev ->
                    val nextList = when (val cur = prev.list) {
                        is ArtifactListState.Ready -> cur.copy(
                            records = listOf(record) + cur.records.filterNot { it.artifactId == record.artifactId },
                            source = if (connected) ArtifactSource.Live else cur.source,
                        )
                        else -> ArtifactListState.Ready(
                            records = listOf(record),
                            source = if (connected) ArtifactSource.Live else ArtifactSource.Unavailable,
                        )
                    }
                    prev.copy(list = nextList)
                }
                onSuccess?.invoke(record)
            }
            is HostCallResult.Failure -> updateActionState(owner) {
                it.copy(actionError = result.error.displayMessage ?: fallbackError)
            }
        }
    } finally {
        updateActionState(owner) { it.copy(actionBusy = false) }
    }
}
