package si.goat.mobile.features.cloudprojects

data class ProjectAlert(
    val title: String,
    val message: String,
)

data class CloudProjectsUiState(
    val account: CloudAccountSnapshot = CloudAccountSnapshot(),
    val cloudRun: CloudRunCard? = null,
    val cloudThreadId: String? = null,
    val retryingCloudRun: Boolean = false,
    val cloudRetryError: String? = null,
    val projects: List<ProjectGroup> = emptyList(),
    val projectsLoading: Boolean = false,
    val projectsLoadError: String? = null,
    val overviewFilter: ProjectOverviewFilterState = ProjectOverviewFilterState(),
    val projectRemovedSignal: Long = 0L,
    val pendingRemoval: ProjectRemovalPlan? = null,
    val removing: Boolean = false,
    val savingProjectGroupId: String? = null,
    val organizingProjectGroupId: String? = null,
    val updatingActionsCheckout: CheckoutKey? = null,
    val alert: ProjectAlert? = null,
    val qr: QrApprovalUiState = QrApprovalUiState(),
    val shares: List<IncomingShareDraft> = emptyList(),
    val shareImportError: String? = null,
    val shareUnavailableAlert: Boolean = false,
) {
    /** apps/mobile/src/features/sharing/incoming-share-inbox.ts:32-45 and IncomingShareProvider.tsx:155. */
    val pendingShare: IncomingShareDraft? get() = shares.firstOrNull()
    fun canRetryCloudRun(threadId: String): Boolean =
        threadId.isNotBlank() && threadId == cloudThreadId && !retryingCloudRun && cloudRun?.canRetry == true
}
