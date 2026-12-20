package si.goat.mobile.features.artifacts

import kotlinx.coroutines.flow.update
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.HostCallResult

/**
 * Mutation flows for [ArtifactsController] (pin, rename, star, delete, restore), mirroring RN
 * `ScopedArtifacts` (ArtifactsBrowser.tsx:406-524).
 *
 * The on-screen action state (busy, error, the rename field, the shown version) belongs to the artifact that
 * was open when an action started. Opening another artifact starts it idle, so a late answer for the earlier
 * one only updates data (cache, list record) and leaves the current artifact's action state alone. RN changes
 * that state without checking (ArtifactsBrowser.tsx:457-524).
 */
private inline fun ArtifactsController.updateActionState(owner: Int, crossinline change: (ArtifactsUiState) -> ArtifactsUiState) {
    if (owner == currentOpenSeq()) mutableState.update { change(it) }
}

internal suspend fun ArtifactsController.runTogglePin(
    state: ArtifactViewerState,
    version: Int,
    pinned: Boolean,
) {
    mutableState.update { prev ->
        val v = prev.viewer ?: return@update prev
        prev.copy(viewer = v.copy(pinBusy = true, pinMessage = null))
    }
    val seq = currentOpenSeq()
    val id = state.artifact.artifactId
    val result = host.setArtifactPinned(environmentId, id, version, pinned)
    if (stopOnDenial(result)) return
    when (result) {
        is HostCallResult.Success -> {
            cache.writeDetail(result.value, now = nowMs())
            notePinned(result.value)
            val updated = result.value.artifact
            val cachedList = cache.readList()
            if (cachedList != null) {
                cache.writeList(
                    cachedList.value.map { if (it.artifactId == id) updated else it },
                    now = nowMs(),
                )
            }
            mutableState.update { prev ->
                val nextList = when (val currentList = prev.list) {
                    is ArtifactListState.Ready -> currentList.copy(
                        records = currentList.records.map { if (it.artifactId == id) updated else it },
                    )
                    else -> currentList
                }
                val nextViewer = prev.viewer?.let { v ->
                    if (v.artifact.artifactId != id || currentOpenSeq() != seq) {
                        v
                    } else {
                        v.copy(
                            artifact = updated,
                            detail = result.value,
                            detailSource = ArtifactSource.Live,
                            pinBusy = false,
                        )
                    }
                }
                prev.copy(list = nextList, viewer = nextViewer)
            }
        }
        is HostCallResult.Failure -> {
            val message = if (result.error.isPinLimit) {
                artifactPinLimitErrorMessage(strings)
            } else {
                result.error.displayMessage ?: strings.pinChangeFailed()
            }
            mutableState.update { prev ->
                val v = prev.viewer
                if (v == null || v.artifact.artifactId != id || currentOpenSeq() != seq) return@update prev
                prev.copy(viewer = v.copy(pinBusy = false, pinMessage = message))
            }
        }
    }
}

internal suspend fun ArtifactsController.runRename(state: ArtifactViewerState, title: String) {
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val owner = currentOpenSeq()
    val result = host.renameArtifact(environmentId, state.artifact.artifactId, title)
    if (stopOnDenial(result)) return
    updateActionState(owner) { it.copy(actionBusy = false) }
    when (result) {
        is HostCallResult.Success -> {
            cache.writeDetail(result.value, now = nowMs())
            updateRecord(result.value.artifact)
            mutableState.update { prev ->
                val nextViewer = prev.viewer?.let { v ->
                    if (v.artifact.artifactId == state.artifact.artifactId) {
                        v.copy(detail = result.value)
                    } else {
                        v
                    }
                }
                prev.copy(viewer = nextViewer)
            }
            updateActionState(owner) { it.copy(renameOpen = false) }
        }
        is HostCallResult.Failure -> {
            updateActionState(owner) {
                it.copy(actionError = result.error.displayMessage ?: strings.renameFailed())
            }
        }
    }
}

internal suspend fun ArtifactsController.runStar(state: ArtifactViewerState) {
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val owner = currentOpenSeq()
    val result = host.setArtifactStarred(environmentId, state.artifact.artifactId, !state.artifact.starred)
    if (stopOnDenial(result)) return
    updateActionState(owner) { it.copy(actionBusy = false) }
    when (result) {
        is HostCallResult.Success -> {
            cache.writeDetail(result.value, now = nowMs())
            updateRecord(result.value.artifact)
        }
        is HostCallResult.Failure -> {
            updateActionState(owner) {
                it.copy(actionError = result.error.displayMessage ?: strings.starChangeFailed())
            }
        }
    }
}

internal suspend fun ArtifactsController.runDelete(state: ArtifactViewerState, onDeleted: () -> Unit) {
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val seq = currentOpenSeq()
    val result = host.deleteArtifact(environmentId, state.artifact.artifactId, state.artifact.latestVersion)
    if (stopOnDenial(result)) return
    when (result) {
        is HostCallResult.Success -> {
            cache.remove(state.artifact.artifactId)
            ArtifactNoticeStore.setNotice(strings.deletedNotice())
            val stale = seq != currentOpenSeq()
            mutableState.update { prev ->
                val nextList = when (val currentList = prev.list) {
                    is ArtifactListState.Ready -> currentList.copy(
                        records = currentList.records.filter { it.artifactId != state.artifact.artifactId },
                    )
                    else -> currentList
                }
                // The deleted artifact leaves the list even when another one was opened meanwhile.
                if (stale) prev.copy(list = nextList) else prev.copy(
                    actionBusy = false,
                    list = nextList,
                    sheet = null,
                    confirmDelete = false,
                    viewer = null,
                )
            }
            // RN bumps readSeq before its open check (ArtifactsBrowser.tsx:524-527). When another artifact was
            // opened meanwhile, that bump drops the new artifact's text read and leaves it loading, so the
            // bump only happens while the deleted artifact is still the one shown.
            if (stale) return
            bumpReadSeq()
            onDeleted()
        }
        is HostCallResult.Failure -> {
            if (seq != currentOpenSeq()) return
            mutableState.update {
                it.copy(
                    actionBusy = false,
                    actionError = result.error.displayMessage ?: strings.deleteFailed(),
                )
            }
        }
    }
}

internal suspend fun ArtifactsController.runRestore(
    state: ArtifactViewerState,
    version: Int,
    connected: Boolean,
) {
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val owner = currentOpenSeq()
    val result = host.restoreArtifactVersion(
        environmentId = environmentId,
        artifactId = state.artifact.artifactId,
        version = version,
        expectedVersion = state.artifact.latestVersion,
    )
    if (stopOnDenial(result)) return
    updateActionState(owner) { it.copy(actionBusy = false) }
    when (result) {
        is HostCallResult.Success -> {
            updateRecord(result.value.artifact)
            val detailResult = host.getArtifact(environmentId, state.artifact.artifactId)
            if (stopOnDenial(detailResult)) return
            when (detailResult) {
                is HostCallResult.Success -> {
                    cache.writeDetail(detailResult.value, now = nowMs())
                    // The restored version is shown only while its artifact is still the open one.
                    if (owner != currentOpenSeq()) return
                    showVersionInternal(
                        artifact = result.value.artifact,
                        detail = detailResult.value,
                        wanted = result.value.version.version,
                        connected = connected,
                    )
                }
                is HostCallResult.Failure -> {
                    updateActionState(owner) {
                        it.copy(actionError = detailResult.error.displayMessage ?: strings.versionsLoadFailed())
                    }
                }
            }
        }
        is HostCallResult.Failure -> {
            val message = if (result.error.isVersionConflict) {
                strings.versionConflict()
            } else {
                result.error.displayMessage ?: strings.restoreFailed()
            }
            updateActionState(owner) { it.copy(actionError = message) }
        }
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
) {
    val owner = currentOpenSeq()
    val parityHost = host as? ArtifactParityHost
    if (parityHost == null) {
        updateActionState(owner) { it.copy(actionError = "Artifact creation is not attached.") }
        return
    }
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val result = parityHost.createArtifact(environmentId, title, kind, text, threadId, projectId)
    // NOTE: `artifact_create` can be refused as `LocalUiOnly` on phone sessions; never call
    // `stopOnDenial` (which wipes the offline cache and transitions mounted screens to Denied).
    if (!cache.current()) return
    updateActionState(owner) { it.copy(actionBusy = false) }
    when (result) {
        is HostCallResult.Success -> {
            val record = result.value.artifact
            val cached = cache.readList()
            if (cached != null) {
                cache.writeList(
                    listOf(record) + cached.value.filterNot { it.artifactId == record.artifactId },
                    now = nowMs(),
                )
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
            onCreated?.invoke(record)
        }
        is HostCallResult.Failure -> {
            updateActionState(owner) {
                it.copy(actionError = result.error.displayMessage ?: "Could not create artifact.")
            }
        }
    }
}

internal suspend fun ArtifactsController.runUpdate(
    state: ArtifactViewerState,
    text: String,
    connected: Boolean,
) {
    val owner = currentOpenSeq()
    val parityHost = host as? ArtifactParityHost
    if (parityHost == null) {
        updateActionState(owner) { it.copy(actionError = "Artifact editing is not attached.") }
        return
    }
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val result = parityHost.updateArtifact(
        environmentId = environmentId,
        artifactId = state.artifact.artifactId,
        expectedVersion = state.artifact.latestVersion,
        text = text,
    )
    if (stopOnDenial(result)) return
    updateActionState(owner) { it.copy(actionBusy = false) }
    when (result) {
        is HostCallResult.Success -> {
            updateRecord(result.value.artifact)
            val detailResult = host.getArtifact(environmentId, state.artifact.artifactId)
            if (stopOnDenial(detailResult)) return
            when (detailResult) {
                is HostCallResult.Success -> {
                    cache.writeDetail(detailResult.value, now = nowMs())
                    if (owner != currentOpenSeq()) return
                    showVersionInternal(
                        artifact = result.value.artifact,
                        detail = detailResult.value,
                        wanted = result.value.version.version,
                        connected = connected,
                    )
                }
                is HostCallResult.Failure -> {
                    updateActionState(owner) {
                        it.copy(actionError = detailResult.error.displayMessage ?: strings.versionsLoadFailed())
                    }
                }
            }
        }
        is HostCallResult.Failure -> {
            val message = if (result.error.isVersionConflict) {
                strings.versionConflict()
            } else {
                result.error.displayMessage ?: "Could not update artifact."
            }
            updateActionState(owner) { it.copy(actionError = message) }
        }
    }
}

internal suspend fun ArtifactsController.runPromote(
    threadId: String,
    path: String,
    title: String?,
    kind: String?,
    onPromoted: ((ArtifactRecord) -> Unit)?,
) {
    val owner = currentOpenSeq()
    val parityHost = host as? ArtifactParityHost
    if (parityHost == null) {
        updateActionState(owner) { it.copy(actionError = "Artifact promotion is not attached.") }
        return
    }
    mutableState.update { it.copy(actionBusy = true, actionError = null) }
    val result = parityHost.promoteArtifact(environmentId, threadId, path, title, kind)
    // NOTE: `artifact_promote` can be refused as `LocalUiOnly` on phone sessions; never wipe offline cache.
    if (!cache.current()) return
    updateActionState(owner) { it.copy(actionBusy = false) }
    when (result) {
        is HostCallResult.Success -> {
            val record = result.value.artifact
            val cached = cache.readList()
            if (cached != null) {
                cache.writeList(
                    listOf(record) + cached.value.filterNot { it.artifactId == record.artifactId },
                    now = nowMs(),
                )
            }
            mutableState.update { prev ->
                val nextList = when (val cur = prev.list) {
                    is ArtifactListState.Ready -> cur.copy(
                        records = listOf(record) + cur.records.filterNot { it.artifactId == record.artifactId },
                    )
                    else -> ArtifactListState.Ready(records = listOf(record), source = ArtifactSource.Live)
                }
                prev.copy(list = nextList)
            }
            onPromoted?.invoke(record)
        }
        is HostCallResult.Failure -> {
            updateActionState(owner) {
                it.copy(actionError = result.error.displayMessage ?: "Could not promote file to artifact.")
            }
        }
    }
}
