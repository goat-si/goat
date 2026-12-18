package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * Boundary between the thin Jetpack Compose UI shell and the Rust UniFFI runtime (`M1-INT`)
 * plus extracted Android core libraries (`M2-A`).
 *
 * All connection orchestration, outbox delivery, SQLite projections, and pairing crypto belong
 * behind this interface so Compose holds presentation state only.
 */
interface GoatCoreClient {
    val penChannel: PenChannel

    val workspace: StateFlow<WorkspaceSnapshot>

    val pairingState: StateFlow<PairingState>

    fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?>

    /** Live streaming token stream for a single thread, observed inside leaf composables only. */
    fun observeStreamingDelta(threadId: String): StateFlow<String>

    suspend fun refreshWorkspace(): CoreActionResult

    suspend fun submitPairingLink(rawLink: String): CoreActionResult

    suspend fun sendMessage(threadId: String, text: String): CoreActionResult

    suspend fun respondToInboxItem(itemId: String, approve: Boolean): CoreActionResult
}

/**
 * Honest default binding used in the M2-C scaffold before `M1-INT` UniFFI `.so` + Kotlin bindings
 * and `M2-A` `native/android/libs` modules are linked. Never fabricates fake data or fake success.
 */
class UnboundGoatCoreClient(
    override val penChannel: PenChannel = PenChannel.fromBuildConfig(),
    private val unboundReason: String = DEFAULT_UNBOUND_REASON,
) : GoatCoreClient {

    private val _workspace = MutableStateFlow(
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Unbound(unboundReason),
            activeEnvironmentName = null,
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = DEFAULT_LIBRARY_SECTIONS,
        ),
    )
    override val workspace: StateFlow<WorkspaceSnapshot> = _workspace.asStateFlow()

    private val _pairingState = MutableStateFlow<PairingState>(
        PairingState.Unbound(unboundReason),
    )
    override val pairingState: StateFlow<PairingState> = _pairingState.asStateFlow()

    private val emptyThread = MutableStateFlow<ThreadDetailSnapshot?>(null).asStateFlow()
    private val emptyDelta = MutableStateFlow("").asStateFlow()

    override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = emptyThread

    override fun observeStreamingDelta(threadId: String): StateFlow<String> = emptyDelta

    override suspend fun refreshWorkspace(): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun submitPairingLink(rawLink: String): CoreActionResult {
        if (rawLink.isBlank()) {
            return CoreActionResult.Rejected("Enter a GOAT 2 pairing link or code.")
        }
        return CoreActionResult.Unavailable(unboundReason)
    }

    override suspend fun sendMessage(threadId: String, text: String): CoreActionResult {
        if (text.isBlank()) {
            return CoreActionResult.Rejected("Message text cannot be empty.")
        }
        return CoreActionResult.Unavailable(unboundReason)
    }

    override suspend fun respondToInboxItem(itemId: String, approve: Boolean): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    companion object {
        const val DEFAULT_UNBOUND_REASON =
            "Rust client core (M1-INT) is not linked into this scaffold build yet."

        val DEFAULT_LIBRARY_SECTIONS: List<LibrarySectionSummary> = listOf(
            LibrarySectionSummary(
                id = LibrarySectionId.NOTES,
                title = "Notes",
                subtitle = "Shared project notes and drafts",
                itemCount = null,
            ),
            LibrarySectionSummary(
                id = LibrarySectionId.ARTIFACTS,
                title = "Artifacts",
                subtitle = "Saved reports, diagrams, and previews",
                itemCount = null,
            ),
            LibrarySectionSummary(
                id = LibrarySectionId.PULL_REQUESTS,
                title = "Pull Requests",
                subtitle = "Open reviews and merge checks",
                itemCount = null,
            ),
            LibrarySectionSummary(
                id = LibrarySectionId.MEDIA_STUDIO,
                title = "Media Studio",
                subtitle = "Generated images and captures",
                itemCount = null,
            ),
            LibrarySectionSummary(
                id = LibrarySectionId.USAGE,
                title = "Usage",
                subtitle = "Provider quotas and token ledger",
                itemCount = null,
            ),
            LibrarySectionSummary(
                id = LibrarySectionId.ARCHIVE,
                title = "Archive",
                subtitle = "Archived threads across environments",
                itemCount = null,
            ),
        )
    }
}
