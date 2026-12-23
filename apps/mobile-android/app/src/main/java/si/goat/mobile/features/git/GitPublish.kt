package si.goat.mobile.features.git

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.hostCallNotAttached
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.navigation.GoatThreadRef

/** What publish_repository takes from the person (goat2_contracts::ClientFrame::PublishRepository). */
data class GitPublishRequest(
    /** "owner/name" on GitHub. */
    val repository: String,
    /** The GitHub account the computer must be signed in with, as the form showed it. */
    val account: String,
    val isPrivate: Boolean = true,
    val remoteName: String = "origin",
    val protocol: String = "ssh",
)

/** A repository answered by publish_repository. [pushed] is false when the folder has no commit to push yet. */
data class GitPublishOutcome(val repository: String, val url: String?, val pushed: Boolean)

/** Host calls of this lane that are not part of [GitHostCalls], whose implementations other lanes own. */
interface GitExtraHostCalls {
    /** Branches whose name holds [query], from the whole repository and not only the pages loaded so far. */
    suspend fun searchGitBranches(
        environmentId: String,
        threadId: String,
        query: String,
        cursor: Int?,
        refKind: GitRefKind,
    ): CoreValueResult<GitBranchPage>

    /** The GitHub account the thread's computer publishes with; null when it is not signed in. */
    suspend fun loadPublishAccount(environmentId: String, threadId: String): CoreValueResult<String?>

    suspend fun publishRepository(environmentId: String, threadId: String, request: GitPublishRequest): CoreValueResult<GitPublishOutcome>
}

/** The calls [client] can make, or null when it reaches no real host (previews, unbound clients). */
internal fun gitExtraCallsFor(client: GoatCoreClient): GitExtraHostCalls? {
    if (client is GitExtraHostCalls) return client
    if (!LiveHostRuntimeRegistry.reachesLiveHosts(client)) return null
    return object : GitExtraHostCalls {
        private fun live() = LiveHostRuntimeRegistry.resolve(client)?.let(::LiveGitHostCalls)

        override suspend fun searchGitBranches(environmentId: String, threadId: String, query: String, cursor: Int?, refKind: GitRefKind) =
            live()?.searchGitBranches(environmentId, threadId, query, cursor, refKind) ?: hostCallNotAttached()

        override suspend fun loadPublishAccount(environmentId: String, threadId: String) =
            live()?.loadPublishAccount(environmentId, threadId) ?: hostCallNotAttached()

        override suspend fun publishRepository(environmentId: String, threadId: String, request: GitPublishRequest) =
            live()?.publishRepository(environmentId, threadId, request) ?: hostCallNotAttached()
    }
}

/** A repository without a remote can be published; one whose publishing stopped half way can be resumed (WEB V1GitActionsControl.tsx). */
fun canPublishRepository(status: GitThreadStatusSnapshot?): Boolean =
    status != null && status.isRepo && status.capabilities.canWriteSourceControl &&
        (!status.hasPrimaryRemote || status.pendingPublish != null)

data class GitPublishUiState(
    val isLoading: Boolean = true,
    /** Null after loading when the computer is not signed in to GitHub. */
    val account: String? = null,
    val repository: String = "",
    val isPrivate: Boolean = true,
    val isPublishing: Boolean = false,
    val error: String? = null,
    val published: GitPublishOutcome? = null,
    /** An earlier try that stopped half way; the computer goes on with exactly this one. */
    val pending: GitPublishRequest? = null,
) {
    val canPublish: Boolean
        get() = account != null && !isPublishing && published == null && REPOSITORY.matches(repository.trim())

    private companion object {
        val REPOSITORY = Regex("[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+")
    }
}

/** Publishes a thread's folder to GitHub (WEB forge/PublishRepositoryDialog.tsx). */
internal class GitPublishController(
    private val ref: GoatThreadRef,
    private val calls: GitExtraHostCalls,
    private val scope: CoroutineScope,
    private val onPublished: () -> Unit,
) {
    private val _uiState = MutableStateFlow(GitPublishUiState())
    val uiState: StateFlow<GitPublishUiState> = _uiState.asStateFlow()

    fun load(status: GitThreadStatusSnapshot?) {
        val pending = status?.pendingPublish
        _uiState.update {
            it.copy(
                isLoading = true, error = null, pending = pending,
                repository = pending?.repository ?: it.repository,
                isPrivate = pending?.isPrivate ?: it.isPrivate,
            )
        }
        scope.launch {
            when (val loaded = calls.loadPublishAccount(ref.environmentId, ref.threadId)) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(isLoading = false, error = loaded.message) }
                is CoreValueResult.Success -> _uiState.update {
                    val account = pending?.account ?: loaded.value
                    val folder = status?.cwd?.split('/', '\\')?.lastOrNull(String::isNotBlank)
                        ?.replace(Regex("[^A-Za-z0-9_.-]+"), "-")?.trim('-').orEmpty()
                    it.copy(isLoading = false, account = account, repository = it.repository.ifEmpty { if (account == null) "" else "$account/$folder" })
                }
            }
        }
    }

    fun updateRepository(text: String) = _uiState.update { if (it.pending == null) it.copy(repository = text.take(256), error = null) else it }
    fun updatePrivate(isPrivate: Boolean) = _uiState.update { if (it.pending == null) it.copy(isPrivate = isPrivate) else it }

    fun publish() {
        val state = _uiState.value
        val account = state.account ?: return
        if (!state.canPublish) return
        val request = state.pending ?: GitPublishRequest(state.repository.trim(), account, state.isPrivate)
        _uiState.update { it.copy(isPublishing = true, error = null) }
        scope.launch {
            val result = calls.publishRepository(ref.environmentId, ref.threadId, request)
            _uiState.update {
                when (result) {
                    is CoreValueResult.Success -> it.copy(isPublishing = false, published = result.value)
                    // The computer goes on from where it stopped when the same request comes again.
                    is CoreValueResult.Failure -> it.copy(isPublishing = false, error = result.message)
                }
            }
            onPublished()
        }
    }
}
