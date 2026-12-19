package si.goat.mobile.features.pullrequests.activity

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestDiffInput
import si.goat.mobile.features.pullrequests.data.PullRequestEnvironment
import si.goat.mobile.features.pullrequests.data.PullRequestReviewGuideResult
import si.goat.mobile.features.pullrequests.data.PullRequestReviewGuideRun
import si.goat.mobile.features.pullrequests.data.PullRequestTarget

data class PullRequestGuideUiState(
    val enabled: Boolean = false,
    val canWrite: Boolean = false,
    val data: PullRequestReviewGuideResult? = null,
    val isPending: Boolean = false,
    val starting: Boolean = false,
    val startError: String? = null,
    val error: String? = null,
) {
    val derived: ReviewGuideDerivedState
        get() = deriveReviewGuideState(data)

    val running: Boolean
        get() = starting || data?.run is PullRequestReviewGuideRun.Running

    val notice: GuideNoticeModel
        get() = computeGuideNoticeState(
            data = data,
            isPending = isPending,
            running = running,
            startError = startError,
            error = error,
        )
}

/**
 * Process-scoped word wrap preference shared between GuideOutline and PullRequestGuideStopScreen
 * (mirrors RN AppearancePreferences.codeWordBreak).
 */
object GuideWordWrapPreference {
    private val _enabled = MutableStateFlow(false)
    val enabled: StateFlow<Boolean> = _enabled.asStateFlow()

    fun toggle() {
        _enabled.update { !it }
    }

    fun set(value: Boolean) {
        _enabled.value = value
    }
}

/**
 * State holder for PR review guide tab and guide stop (RN guide/useReviewGuide.ts:14-61).
 *
 * Generating a guide requires the environment to be connected AND have [PullRequestEnvironment.canOperate].
 * Polls every 5 seconds while visible, enabled, and running.
 */
class PullRequestGuideStateHolder(
    private val target: PullRequestTarget,
    environment: PullRequestEnvironment?,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
) {
    private val _uiState = MutableStateFlow(
        PullRequestGuideUiState(
            enabled = environment?.reviewGuidesEnabled == true,
            canWrite = environment?.connected == true && environment.canOperate,
            isPending = environment?.reviewGuidesEnabled == true,
        ),
    )
    val uiState: StateFlow<PullRequestGuideUiState> = _uiState.asStateFlow()

    private var writeInFlight = false
    private var pollingActive = false
    private var pollJob: Job? = null

    fun updateEnvironment(environment: PullRequestEnvironment?) {
        val enabled = environment?.reviewGuidesEnabled == true
        val canWrite = environment?.connected == true && environment.canOperate
        val wasEnabled = _uiState.value.enabled
        _uiState.update { state ->
            state.copy(
                enabled = enabled,
                canWrite = canWrite,
                isPending = if (enabled && !wasEnabled && state.data == null) true else state.isPending,
            )
        }
        syncPolling()
        if (enabled && !wasEnabled) {
            load()
        }
    }

    fun load() {
        if (!_uiState.value.enabled) return
        scope.launch(dispatcher) {
            loadInternal()
        }
    }

    private suspend fun loadInternal() {
        if (!_uiState.value.enabled) return
        _uiState.update { it.copy(isPending = true) }
        when (val result = coreClient.loadPullRequestReviewGuide(target.ref)) {
            is CoreValueResult.Success -> {
                _uiState.update { state ->
                    state.copy(
                        data = result.value,
                        isPending = false,
                        error = null,
                    )
                }
            }
            is CoreValueResult.Failure -> {
                _uiState.update { state ->
                    state.copy(
                        isPending = false,
                        error = result.message,
                    )
                }
            }
        }
        syncPolling()
    }

    fun write() {
        val snapshot = _uiState.value
        if (!snapshot.enabled || !snapshot.canWrite || snapshot.running || writeInFlight) return
        writeInFlight = true
        _uiState.update { it.copy(starting = true, startError = null) }
        scope.launch(dispatcher) {
            try {
                when (val result = coreClient.generatePullRequestReviewGuide(target.ref)) {
                    is CoreValueResult.Success -> {
                        _uiState.update { state ->
                            val merged = result.value.copy(
                                guide = result.value.guide ?: state.data?.guide,
                            )
                            state.copy(
                                data = merged,
                                starting = false,
                                startError = null,
                                error = null,
                            )
                        }
                    }
                    is CoreValueResult.Failure -> {
                        val detail = result.message.ifBlank { "Could not start the review guide." }
                        _uiState.update { state ->
                            state.copy(
                                starting = false,
                                startError = detail,
                            )
                        }
                    }
                }
            } finally {
                writeInFlight = false
                syncPolling()
            }
        }
    }

    fun setPollingActive(active: Boolean) {
        if (pollingActive == active) return
        pollingActive = active
        syncPolling()
    }

    private fun syncPolling() {
        val state = _uiState.value
        val shouldPoll = pollingActive && state.enabled && state.running
        if (!shouldPoll) {
            pollJob?.cancel()
            pollJob = null
            return
        }
        if (pollJob?.isActive == true) return
        pollJob = scope.launch(dispatcher) {
            while (isActive) {
                delay(POLL_INTERVAL_MS)
                val current = _uiState.value
                if (!pollingActive || !current.enabled || !current.running) break
                loadInternal()
            }
        }
    }

    companion object {
        const val POLL_INTERVAL_MS: Long = 5_000L
    }
}

data class PullRequestGuideStopDiffState(
    val detail: PullRequestDetail? = null,
    val environment: PullRequestEnvironment? = null,
    val filesByPath: Map<String, List<GuideDiffRow>> = emptyMap(),
    val loadingDiff: Boolean = false,
    val diffError: String? = null,
    val nextCursor: String? = null,
)

/**
 * Loads PR detail, environment, and paginated unified diff files required by a guide stop
 * (RN PullRequestGuideScreen.tsx:113-147).
 */
class PullRequestGuideStopLoader(
    private val target: PullRequestTarget,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
) {
    private val _state = MutableStateFlow(PullRequestGuideStopDiffState())
    val state: StateFlow<PullRequestGuideStopDiffState> = _state.asStateFlow()

    private val accumulatedPatch = StringBuilder()
    private var diffLoadedOnce = false

    fun loadContext(onEnvironment: (PullRequestEnvironment?) -> Unit) {
        scope.launch(dispatcher) {
            val envs = (coreClient.loadPullRequestEnvironments() as? CoreValueResult.Success)?.value
            val env = envs?.firstOrNull { it.id == target.environmentId }
            val detail = (coreClient.loadPullRequestDetail(target.ref) as? CoreValueResult.Success)?.value
            _state.update { it.copy(environment = env, detail = detail) }
            onEnvironment(env)
        }
    }

    fun ensureDiffLoadedFor(wantedPaths: List<String>) {
        if (wantedPaths.isEmpty()) return
        val current = _state.value
        if (current.loadingDiff || current.diffError != null) return
        val missing = wantedPaths.any { it !in current.filesByPath }
        if (diffLoadedOnce && (!missing || current.nextCursor == null)) return

        scope.launch(dispatcher) {
            _state.update { it.copy(loadingDiff = true) }
            var cursor = _state.value.nextCursor
            while (true) {
                when (val result = coreClient.loadPullRequestDiff(PullRequestDiffInput(target.ref, cursor = cursor))) {
                    is CoreValueResult.Success -> {
                        diffLoadedOnce = true
                        if (result.value.patch.isNotEmpty()) {
                            if (accumulatedPatch.isNotEmpty() && !accumulatedPatch.endsWith("\n")) {
                                accumulatedPatch.append('\n')
                            }
                            accumulatedPatch.append(result.value.patch)
                        }
                        val parsed = parseUnifiedPatchFiles(accumulatedPatch.toString())
                        cursor = result.value.nextCursor
                        val stillMissing = wantedPaths.any { it !in parsed }
                        _state.update {
                            it.copy(
                                filesByPath = parsed,
                                nextCursor = cursor,
                                diffError = null,
                                loadingDiff = stillMissing && cursor != null,
                            )
                        }
                        if (!stillMissing || cursor == null) break
                    }
                    is CoreValueResult.Failure -> {
                        diffLoadedOnce = true
                        _state.update {
                            it.copy(
                                loadingDiff = false,
                                diffError = result.message,
                            )
                        }
                        break
                    }
                }
            }
        }
    }
}
