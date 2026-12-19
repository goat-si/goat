package si.goat.mobile.features.reviewdecisions

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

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
    val commentAttachments: List<ReviewCommentImageAttachment> = emptyList(),
    val composer: ComposerInsertion = ComposerInsertion(),
    val cursor: Int = 0,
    val alert: ReviewAlert? = null,
    val history: DecisionHistoryUiState = DecisionHistoryUiState(),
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
 * Selection gestures follow useReviewCommentSelectionController.ts:73-138.
 * Comment attachments follow ReviewCommentComposerSheet.tsx:116-220 and thread-draft-review.ts:17-44.
 * Draft insertion follows use-composer-drafts.ts:299-318 and thread-draft-review.ts:19-34.
 * History follows apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:61-165.
 * Context records stop at 200, matching COMPOSER_CONTEXT_MAX_RECORDS.
 */
class ReviewAndDecisionsViewModel(
    private val repository: ReviewDecisionsRepository,
    environments: List<DecisionEnvironment> = emptyList(),
    projects: List<DecisionProjectScope> = emptyList(),
    private val attachmentReleaser: ReviewCommentAttachmentReleaser =
        AppOwnedReviewAttachmentReleaser.forRegisteredAppDirectories(),
) : ViewModel() {
    private val _uiState = MutableStateFlow(
        ReviewDecisionsUiState(
            history = DecisionHistoryUiState(projects = projects).withTargets(environments),
        ),
    )
    val uiState: StateFlow<ReviewDecisionsUiState> = _uiState.asStateFlow()

    fun loadReview(sectionId: String, sectionTitle: String, files: List<ReviewFile>) {
        releaseCommentAttachments(_uiState.value.commentAttachments)
        _uiState.value = _uiState.value.copy(
            sectionId = sectionId,
            sectionTitle = sectionTitle,
            files = files,
            revealedFileIds = emptySet(),
            pendingRange = null,
            target = null,
            commentAttachments = emptyList(),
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

    /**
     * RN `onPressLine` (useReviewCommentSelectionController.ts:82-131):
     * tapping another line in the same file completes the range while keeping the anchor;
     * tapping the anchor line itself opens the single-line composer and clears `pendingRange`
     * so `"Select range end"` can never stay trapped.
     */
    fun tapLine(filePath: String, lineIndex: Int) {
        val located = locate(filePath, lineIndex) ?: return
        val state = _uiState.value
        val pending = state.pendingRange
        if (pending != null && pending.filePath == filePath) {
            if (pending.lineIndex == lineIndex) {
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
                return
            }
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

    /** RN `clearSelection` (`clearReviewCommentTarget`, useReviewCommentSelectionController.ts:137). */
    fun clearSelection() {
        _uiState.value = _uiState.value.copy(
            pendingRange = null,
            target = null,
        )
    }

    fun openComposer() {
        _uiState.value = _uiState.value.copy(composerOpen = true)
    }

    /** RN `dismissComposer` + unmount release (ReviewCommentComposerSheet.tsx:105-114,170-173). */
    fun dismissComposer() {
        val state = _uiState.value
        releaseCommentAttachments(state.commentAttachments)
        _uiState.value = state.copy(
            composerOpen = false,
            target = null,
            pendingRange = null,
            commentDraft = "",
            commentAttachments = emptyList(),
        )
    }

    fun updateComment(text: String) {
        _uiState.value = _uiState.value.copy(commentDraft = text)
    }

    /** RN `handlePickImages` (ReviewCommentComposerSheet.tsx:193-203, composerImages.ts:1038-1234). */
    fun addPickedCommentImages(candidates: List<ReviewCommentImageAttachment>) {
        val state = _uiState.value
        val validation = ReviewCommentAttachmentPolicy.validatePickedImages(
            candidates = candidates,
            existingCount = state.commentAttachments.size,
        )
        releaseCommentAttachments(validation.rejected)
        _uiState.value = state.copy(
            commentAttachments = state.commentAttachments + validation.accepted,
            alert = validation.error?.let { ReviewAlert("Could not add image", it) } ?: state.alert,
        )
    }

    /** RN `handleNativePaste` (ReviewCommentComposerSheet.tsx:174-191, composerImages.ts:1389-1492). */
    fun pasteCommentImages(candidates: List<ReviewCommentImageAttachment>) {
        val state = _uiState.value
        val validation = ReviewCommentAttachmentPolicy.validatePastedImages(
            candidates = candidates,
            existingCount = state.commentAttachments.size,
        )
        releaseCommentAttachments(validation.rejected)
        _uiState.value = state.copy(
            commentAttachments = state.commentAttachments + validation.accepted,
            alert = validation.error?.let { ReviewAlert(REVIEW_COMMENT_PASTE_ALERT_TITLE, it) } ?: state.alert,
        )
    }

    /** RN `ComposerAttachmentStrip.onRemove` (ReviewCommentComposerSheet.tsx:336-342). */
    fun removeCommentAttachment(attachmentId: String) {
        val state = _uiState.value
        val removed = state.commentAttachments.filter { it.id == attachmentId }
        if (removed.isEmpty()) return
        releaseCommentAttachments(removed)
        _uiState.value = state.copy(
            commentAttachments = state.commentAttachments.filterNot { it.id == attachmentId },
        )
    }

    fun setComposerDraft(
        text: String,
        caret: Int = text.length,
        records: List<ComposerContextRecord> = _uiState.value.composer.records,
        attachments: List<ReviewCommentImageAttachment> = _uiState.value.composer.attachments,
    ) {
        _uiState.value = _uiState.value.copy(
            composer = referencedComposer(text, records).copy(attachments = attachments),
            cursor = caret.coerceIn(0, text.length),
        )
    }

    /** apps/mobile/src/state/thread-draft-review.ts:17-44 and state/use-composer-drafts.ts:299-318. */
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
        val attachmentCommit = ReviewCommentAttachmentPolicy.appendToComposer(
            existing = state.composer.attachments,
            incoming = state.commentAttachments,
        )
        releaseCommentAttachments(attachmentCommit.rejected)
        _uiState.value = state.copy(
            composer = next.copy(attachments = attachmentCommit.attachments),
            cursor = before.length + insertion.length,
            target = null,
            pendingRange = null,
            commentDraft = "",
            commentAttachments = emptyList(),
            composerOpen = false,
            alert = attachmentCommit.overflowError?.let { ReviewAlert("Attachment limit reached", it) },
        )
    }

    fun dismissAlert() {
        _uiState.value = _uiState.value.copy(alert = null)
    }

    private fun releaseCommentAttachments(attachments: List<ReviewCommentImageAttachment>) {
        if (attachments.isNotEmpty()) attachmentReleaser.release(attachments)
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

    fun setHistoryProjects(projects: List<DecisionProjectScope>) {
        history = history.copy(projects = projects)
    }

    /** RN `selectProject` (settings-environment-filter.tsx:91-94, SettingsEnvironmentFilterHeader.tsx:176-205). */
    fun selectHistoryProject(projectKey: String?) {
        history = history.copy(selectedProjectKey = projectKey)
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
     * Keep prior data on refresh and preserve server errors via `formatSettingsError` before fallback.
     */
    fun refreshHistory(environmentId: String) {
        val section = history.sections.firstOrNull { it.environment.environmentId == environmentId } ?: return
        val query = DecisionHistoryQuery.of(environmentId, history.includeClosed)
        val generation = ++historyGeneration
        replaceSection(section.copy(loading = true, error = null, generation = generation))
        viewModelScope.launch {
            val result = repository.loadDecisions(query)
            val current = history.sections.firstOrNull { it.generation == generation } ?: return@launch
            val formattedError = result.exceptionOrNull()?.let { cause ->
                DecisionHistoryFormat.formatSettingsError(cause, DecisionHistoryFormat.LOAD_ERROR_FALLBACK)
            }
            replaceSection(
                current.copy(
                    loading = false,
                    page = result.getOrNull() ?: current.page,
                    error = formattedError,
                ),
            )
        }
    }

    private fun replaceSection(section: DecisionHistorySection) {
        history = history.copy(sections = history.sections.map {
            if (it.environment.environmentId == section.environment.environmentId) section else it
        })
    }

    override fun onCleared() {
        releaseCommentAttachments(_uiState.value.commentAttachments)
        super.onCleared()
    }

    private fun locate(filePath: String, lineIndex: Int): LocatedLine? {
        val file = _uiState.value.files.firstOrNull { it.path == filePath } ?: return null
        val line = file.lines.getOrNull(lineIndex) ?: return null
        return LocatedLine(file.lines, line.rowId)
    }

    private data class LocatedLine(val lines: List<ReviewLine>, val rowId: String)

    private fun Char.isJsWhitespace(): Boolean = isWhitespace() || this == '\u00A0' || this == '\uFEFF'
}
