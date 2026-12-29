package si.goat.mobile.features.prs.review

import si.goat.mobile.features.threads.composer.COMPOSER_CONTEXT_MAX_RECORDS
import si.goat.mobile.features.threads.composer.ComposerInsertion
import si.goat.mobile.features.threads.composer.referencedComposer
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.features.inbox.DecisionEnvironment
import si.goat.mobile.features.inbox.DecisionHistoryQuery
import si.goat.mobile.features.inbox.DecisionHistorySection
import si.goat.mobile.features.inbox.DecisionHistoryUiState
import si.goat.mobile.features.inbox.ReviewDecisionsRepository

data class ReviewAlert(val title: String, val message: String)

data class ReviewDecisionsUiState(
    val sectionId: String = "",
    val sectionTitle: String = "",
    val files: List<ReviewFile> = emptyList(),
    val revealedFileIds: Set<String> = emptySet(),
    val pendingRange: PendingReviewCommentRange? = null,
    val target: ReviewCommentTarget? = null,
    val composerOpen: Boolean = false,
    val commentDraft: String = "",
    val isRefreshing: Boolean = false,
    val composer: ComposerInsertion<ComposerContextRecord> = ComposerInsertion(),
    val cursor: Int = 0,
    val alert: ReviewAlert? = null,
    val history: DecisionHistoryUiState = DecisionHistoryUiState(),
    val linkResult: PromptLinkParse? = null,
) {
    val contextRecordCount get() = composer.records.size

    /** Expanded review text and matching caret for legacy consumers. New editors use [composer] and [cursor].
     * packages/shared/src/composerContextLegacySend.ts:9-26.
     */
    val composerDraft get() = composer.expandedReviewText()
    val composerCaret get() = composer.expandedReviewText(cursor).length

    val canSubmitComment: Boolean
        get() = commentDraft.trim().isNotEmpty() && target != null
}

/**
 * Selection gestures follow useReviewCommentSelectionController.ts:81-132.
 * Draft insertion follows use-composer-drafts.ts:299-318 and thread-draft-review.ts:19-34.
 * History follows apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:61-165.
 * Context records stop at 200, matching COMPOSER_CONTEXT_MAX_RECORDS.
 */
class ReviewAndDecisionsViewModel(
    private val repository: ReviewDecisionsRepository,
    environments: List<DecisionEnvironment> = emptyList(),
) : ViewModel() {
    private val _uiState = MutableStateFlow(
        ReviewDecisionsUiState(history = DecisionHistoryUiState().withTargets(environments)),
    )
    val uiState: StateFlow<ReviewDecisionsUiState> = _uiState.asStateFlow()
    private var reviewRefresher: (suspend () -> Unit)? = null

    fun setReviewRefresher(refresher: (suspend () -> Unit)?) {
        reviewRefresher = refresher
    }

    fun refreshReview() {
        if (_uiState.value.isRefreshing) return
        _uiState.value = _uiState.value.copy(isRefreshing = true)
        viewModelScope.launch {
            try {
                reviewRefresher?.invoke()
            } finally {
                _uiState.value = _uiState.value.copy(isRefreshing = false)
            }
        }
    }

    fun loadReview(sectionId: String, sectionTitle: String, files: List<ReviewFile>) {
        _uiState.value = _uiState.value.copy(
            sectionId = sectionId,
            sectionTitle = sectionTitle,
            files = files,
            revealedFileIds = emptySet(),
            pendingRange = null,
            target = null,
        )
    }

    fun revealFile(fileId: String) {
        _uiState.value = _uiState.value.copy(revealedFileIds = _uiState.value.revealedFileIds + fileId)
    }

    fun longPressLine(filePath: String, lineIndex: Int) {
        val located = locate(filePath, lineIndex) ?: return
        val state = _uiState.value
        _uiState.value = state.copy(
            pendingRange = PendingReviewCommentRange(
                sectionId = state.sectionId,
                filePath = filePath,
                lineIndex = lineIndex,
                rowId = located.rowId,
            ),
            target = null,
        )
    }

    fun tapLine(filePath: String, lineIndex: Int) {
        val located = locate(filePath, lineIndex) ?: return
        val state = _uiState.value
        val pending = state.pendingRange
        if (pending != null && pending.filePath == filePath) {
            _uiState.value = state.copy(
                target = ReviewCommentTarget(
                    sectionId = state.sectionId,
                    sectionTitle = state.sectionTitle,
                    filePath = filePath,
                    lines = located.lines,
                    startIndex = minOf(pending.lineIndex, lineIndex),
                    endIndex = maxOf(pending.lineIndex, lineIndex),
                ),
                pendingRange = pending,
            )
            return
        }
        _uiState.value = state.copy(
            target = ReviewCommentTarget(
                sectionId = state.sectionId,
                sectionTitle = state.sectionTitle,
                filePath = filePath,
                lines = located.lines,
                startIndex = lineIndex,
                endIndex = lineIndex,
            ),
            pendingRange = null,
            composerOpen = true,
        )
    }

    fun openComposer() {
        _uiState.value = _uiState.value.copy(composerOpen = true)
    }

    fun dismissComposer() {
        _uiState.value = _uiState.value.copy(
            composerOpen = false,
            target = null,
            pendingRange = null,
            commentDraft = "",
        )
    }

    fun updateComment(text: String) {
        _uiState.value = _uiState.value.copy(commentDraft = text)
    }

    fun setComposerDraft(
        text: String,
        caret: Int = text.length,
        records: List<ComposerContextRecord> = _uiState.value.composer.records,
    ) {
        _uiState.value = _uiState.value.copy(
            composer = referencedComposer(text, records),
            cursor = caret.coerceIn(0, text.length),
        )
    }

    /** apps/mobile/src/state/thread-draft-review.ts:23-31 and state/use-composer-drafts.ts:299-318. */
    fun submitComment() {
        val state = _uiState.value
        val target = state.target
        if (target == null || state.commentDraft.trim().isEmpty()) return
        val record = target.contextRecord(state.commentDraft)
        val reference = "[${record.label}](goat-context://v1/review-comment/${record.contextId})"
        val before = state.composer.text.take(state.cursor)
        val after = state.composer.text.drop(state.cursor)
        val lead = if (before.isNotEmpty() && !before.last().isJsWhitespace()) " " else ""
        val trail = if (after.isEmpty() || !after.first().isJsWhitespace()) " " else ""
        val insertion = lead + reference + trail
        val next = referencedComposer(before + insertion + after, state.composer.records + record)
        if (next.records.size > COMPOSER_CONTEXT_MAX_RECORDS) {
            _uiState.value = state.copy(
                alert = ReviewAlert(
                    title = "Too many context items",
                    message = "Remove some context from the draft and try again.",
                ),
            )
            return
        }
        _uiState.value = state.copy(
            composer = next,
            cursor = before.length + insertion.length,
            target = null,
            pendingRange = null,
            commentDraft = "",
            composerOpen = false,
            alert = null,
        )
    }

    fun dismissAlert() {
        _uiState.value = _uiState.value.copy(alert = null)
    }

    private var history: DecisionHistoryUiState
        get() = _uiState.value.history
        set(value) { _uiState.value = _uiState.value.copy(history = value) }

    private var historyVisible = false

    /** apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:104-110,131-136. */
    fun enterHistory() {
        historyVisible = true
        refreshHistory()
    }

    fun leaveHistory() {
        historyVisible = false
    }

    // A disconnect and reconnect can happen between frames. Start new sections here so
    // loading never depends on Compose observing the intermediate, disconnected state.
    private fun updateHistoryTargets(next: DecisionHistoryUiState) {
        history = next
        if (!historyVisible) return
        next.sections.forEach { section ->
            if (section.generation == 0L) refreshHistory(section.environment.environmentId)
        }
    }

    fun setHistoryEnvironments(environments: List<DecisionEnvironment>) {
        updateHistoryTargets(history.withTargets(machines = environments))
    }

    fun selectAllHistoryEnvironments() {
        updateHistoryTargets(history.withTargets(selection = null))
    }

    /** apps/mobile/src/features/settings/settings-environment-filter.logic.ts:7-19. */
    fun toggleHistoryEnvironment(environmentId: String) {
        val machines = history.environments
        if (machines.none { it.environmentId == environmentId && it.connected }) return
        val known = machines.map { it.environmentId }.toSet()
        val selected = history.selectedIds ?: known
        val next = if (environmentId in selected) selected - environmentId else selected + environmentId
        updateHistoryTargets(history.withTargets(selection = next.takeUnless { it.containsAll(known) }))
    }

    fun setIncludeClosed(includeClosed: Boolean) {
        if (includeClosed == history.includeClosed) return
        history = history.copy(
            includeClosed = includeClosed,
            sections = history.sections.map { DecisionHistorySection(it.environment) },
        )
        refreshHistory()
    }

    fun refreshHistory() {
        history.sections.forEach { refreshHistory(it.environment.environmentId) }
    }

    private var historyGeneration = 0L

    /** apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:120-165.
     * Keep prior data on refresh. Each section owns its latest request, even across reconnection.
     */
    fun refreshHistory(environmentId: String) {
        val section = history.sections.firstOrNull { it.environment.environmentId == environmentId } ?: return
        val query = DecisionHistoryQuery.of(environmentId, history.includeClosed)
        val generation = ++historyGeneration
        replaceSection(section.copy(loading = true, error = null, generation = generation))
        viewModelScope.launch {
            val result = repository.loadDecisions(query)
            val current = history.sections.firstOrNull { it.generation == generation } ?: return@launch
            replaceSection(
                current.copy(
                    loading = false,
                    page = result.getOrNull() ?: current.page,
                    error = if (result.isFailure) "Could not load decisions. Try Refresh." else null,
                ),
            )
        }
    }

    private fun replaceSection(section: DecisionHistorySection) {
        history = history.copy(sections = history.sections.map {
            if (it.environment.environmentId == section.environment.environmentId) section else it
        })
    }

    fun resolvePromptLink(url: String) {
        _uiState.value = _uiState.value.copy(linkResult = PromptLinksResolver.resolve(url))
    }

    private fun locate(filePath: String, lineIndex: Int): LocatedLine? {
        val file = _uiState.value.files.firstOrNull { it.path == filePath } ?: return null
        val line = file.lines.getOrNull(lineIndex) ?: return null
        return LocatedLine(file.lines, line.rowId)
    }

    private data class LocatedLine(val lines: List<ReviewLine>, val rowId: String)

    private fun Char.isJsWhitespace(): Boolean = isWhitespace() || this == '\u00A0' || this == '\uFEFF'
}
