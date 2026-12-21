package si.goat.mobile.features.library.memory

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.MemoryDocument
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryStatus

internal sealed interface MemoryLoad {
    data object Loading : MemoryLoad
    data object Unavailable : MemoryLoad
    data class Error(val message: String) : MemoryLoad
    data class Ready(val status: MemoryStatus?, val files: List<MemoryFile>) : MemoryLoad
}
internal sealed interface MemoryReader {
    data object Closed : MemoryReader
    data class Loading(val file: MemoryFile) : MemoryReader
    data class Error(val file: MemoryFile, val message: String) : MemoryReader
    data class Ready(val file: MemoryFile, val document: MemoryDocument) : MemoryReader
}

/** RN features/library/HostMemoryBrowser.tsx:145-231. */
internal class MemoryController(private val client: GoatMemoryClient?, private val environmentId: String?, private val scope: CoroutineScope) {
    var state by mutableStateOf<MemoryLoad>(MemoryLoad.Loading)
        private set
    var reader by mutableStateOf<MemoryReader>(MemoryReader.Closed)
        private set
    private var loadJob: Job? = null
    private var readJob: Job? = null
    private var loadRevision = 0L
    private var readerRevision = 0L

    fun load() {
        val id = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        if (id == null) {
            loadRevision++
            readerRevision++
            loadJob?.cancel()
            readJob?.cancel()
            state = MemoryLoad.Unavailable
            if (reader is MemoryReader.Loading) reader = MemoryReader.Closed
            return
        }
        val myLoadRevision = ++loadRevision
        val resumeRevision = ++readerRevision
        loadJob?.cancel()
        readJob?.cancel()
        val resume = when (val current = reader) {
            is MemoryReader.Loading -> current.file
            is MemoryReader.Error -> current.file
            is MemoryReader.Ready -> current.file
            MemoryReader.Closed -> null
        }
        if (resume != null) reader = MemoryReader.Loading(resume)
        state = MemoryLoad.Loading
        loadJob = scope.launch {
            try {
                if (client == null) {
                    if (loadRevision == myLoadRevision) state = MemoryLoad.Unavailable
                    return@launch
                }
                // Build 7 P0: overlap `subscribe_memory` (`memoryStatus`) with `memory_list_files`
                // so a slow/absent `memory_status` frame never stalls file listing by 3s.
                val (status, files) = coroutineScope {
                    val statusDeferred = async {
                        try {
                            withTimeoutOrNull(3_000L) { client.memoryStatus(id) }
                        } catch (e: CancellationException) {
                            throw e
                        } catch (_: Exception) {
                            null
                        }
                    }
                    val loadedFiles = client.memoryListFiles(id)
                    val resolvedStatus = try {
                        withTimeoutOrNull(MEMORY_STATUS_POST_FILES_GRACE_MS) { statusDeferred.await() }
                    } catch (e: CancellationException) {
                        throw e
                    } catch (_: Exception) {
                        null
                    } ?: run {
                        statusDeferred.cancel()
                        null
                    }
                    resolvedStatus to loadedFiles
                }
                if (loadRevision != myLoadRevision) return@launch
                state = MemoryLoad.Ready(status, files)
                if (resume != null && readerRevision == resumeRevision) {
                    val authorized = files.firstOrNull { it.path == resume.path }
                    if (authorized == null) closeReader() else open(authorized)
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (loadRevision == myLoadRevision) {
                    state = if (isMemoryUnavailable(e)) MemoryLoad.Unavailable else MemoryLoad.Error(e.message?.takeIf { it.isNotBlank() } ?: "Could not load host memory.")
                }
            } finally {
                if (loadRevision == myLoadRevision) {
                    if (state is MemoryLoad.Loading) {
                        state = if (client == null) MemoryLoad.Unavailable else MemoryLoad.Error("Could not load host memory.")
                    }
                    if (resume != null && readerRevision == resumeRevision && reader is MemoryReader.Loading) {
                        reader = when (val current = state) {
                            is MemoryLoad.Unavailable -> MemoryReader.Closed
                            is MemoryLoad.Error -> MemoryReader.Error(resume, current.message)
                            else -> MemoryReader.Closed
                        }
                    }
                }
            }
        }
    }

    fun open(file: MemoryFile) {
        val id = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        val memoryClient = client
        if (id == null || memoryClient == null) {
            if (reader is MemoryReader.Loading) reader = MemoryReader.Closed
            return
        }
        val myReaderRevision = ++readerRevision
        readJob?.cancel()
        reader = MemoryReader.Loading(file)
        readJob = scope.launch {
            try {
                val doc = memoryClient.memoryReadFile(id, file.path)
                if (readerRevision == myReaderRevision) reader = MemoryReader.Ready(file, doc)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (readerRevision == myReaderRevision) {
                    reader = MemoryReader.Error(file, e.message?.takeIf { it.isNotBlank() } ?: "Could not read memory file.")
                }
            } finally {
                if (readerRevision == myReaderRevision && reader is MemoryReader.Loading) {
                    reader = MemoryReader.Error(file, "Could not read memory file.")
                }
            }
        }
    }

    fun closeReader() { readJob?.cancel(); readerRevision++; reader = MemoryReader.Closed }
    fun cancel() { loadJob?.cancel(); readJob?.cancel() }

    private companion object {
        const val MEMORY_STATUS_POST_FILES_GRACE_MS: Long = 250L
    }
}
