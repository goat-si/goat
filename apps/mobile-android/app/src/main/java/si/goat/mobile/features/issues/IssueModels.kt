package si.goat.mobile.features.issues

import java.util.Locale
import si.goat.mobile.features.devtools.CoreValueResult

/** Repository-scoped issue identity matching `goat2_contracts::IssueRef`. */
data class IssueRef(
    val host: String,
    val repository: String,
    val number: Int,
)

enum class IssueState(val wire: String) {
    OPEN("open"),
    CLOSED("closed"),
    ;

    companion object {
        fun fromWire(raw: String?): IssueState =
            if (raw?.trim().equals("closed", ignoreCase = true)) CLOSED else OPEN
    }
}

enum class IssueStateReason(val wire: String) {
    COMPLETED("completed"),
    NOT_PLANNED("not_planned"),
    REOPENED("reopened"),
    ;

    companion object {
        fun fromWire(raw: String?): IssueStateReason? = when (raw?.trim()?.lowercase(Locale.ROOT)) {
            "completed" -> COMPLETED
            "not_planned" -> NOT_PLANNED
            "reopened" -> REOPENED
            else -> null
        }
    }
}

data class IssueActor(
    val login: String,
    val name: String? = null,
    val avatarUrl: String? = null,
)

data class IssueLabel(
    val name: String,
    val color: String,
)

data class IssueListItem(
    val host: String,
    val repository: String,
    val number: Int,
    val url: String,
    val title: String,
    val state: IssueState,
    val stateReason: String? = null,
    val commentCount: Int = 0,
    val author: IssueActor? = null,
    val labels: List<IssueLabel> = emptyList(),
    val assignees: List<IssueActor> = emptyList(),
    val updatedAt: String = "",
) {
    val ref: IssueRef get() = IssueRef(host = host, repository = repository, number = number)
}

data class IssueDetail(
    val host: String,
    val repository: String,
    val number: Int,
    val url: String,
    val title: String,
    val state: IssueState,
    val stateReason: String? = null,
    val body: String = "",
    val commentCount: Int = 0,
    val author: IssueActor? = null,
    val labels: List<IssueLabel> = emptyList(),
    val assignees: List<IssueActor> = emptyList(),
    val bodyTruncated: Boolean = false,
) {
    val ref: IssueRef get() = IssueRef(host = host, repository = repository, number = number)
}

data class IssueComment(
    val id: Long,
    val url: String,
    val body: String,
    val createdAt: String,
    val author: IssueActor? = null,
    val truncated: Boolean = false,
)

data class IssueCommentPage(
    val items: List<IssueComment>,
    val hasOlder: Boolean,
    val page: Int? = null,
)

data class IssueSearchInput(
    val state: IssueState = IssueState.OPEN,
    val query: String = "",
    val labels: List<String> = emptyList(),
    val assignedToMe: Boolean = false,
    val page: Int = 1,
    val offset: Int? = null,
    val createdSince: String? = null,
    val expectedAccountId: String? = null,
    val expectedHost: String? = null,
    val expectedRepository: String? = null,
)

data class IssueSearchPage(
    val items: List<IssueListItem>,
    val hasMore: Boolean,
    val incomplete: Boolean,
    val nextPage: Int? = null,
    val nextOffset: Int? = null,
)

/** Closed Forge issue write operations matching `goat2_contracts::IssueWriteInput`. */
sealed interface IssueWriteInput {
    val isMutation: Boolean get() = true

    data object Capabilities : IssueWriteInput {
        override val isMutation: Boolean = false
    }

    data class Candidates(val query: String? = null) : IssueWriteInput {
        override val isMutation: Boolean = false
    }

    data class Create(
        val title: String,
        val body: String = "",
        val labels: List<String>? = null,
        val assignees: List<String>? = null,
    ) : IssueWriteInput

    data class Comment(val body: String) : IssueWriteInput

    data class Update(
        val title: String? = null,
        val body: String? = null,
        val labels: List<String>? = null,
        val assignees: List<String>? = null,
    ) : IssueWriteInput

    data class State(
        val state: IssueState,
        val stateReason: IssueStateReason? = null,
    ) : IssueWriteInput
}

/** Closed Forge issue write outcomes matching `goat2_contracts::IssueWriteResult`. */
sealed interface IssueWriteResult {
    data class Capabilities(
        val accountId: String,
        val create: Boolean,
        val comment: Boolean,
        val update: Boolean,
        val close: Boolean,
        val reopen: Boolean,
        val metadata: Boolean,
    ) : IssueWriteResult

    data class Candidates(
        val labels: List<String>,
        val assignees: List<String>,
        val truncated: Boolean,
    ) : IssueWriteResult

    data class Created(
        val number: Int,
        val url: String,
    ) : IssueWriteResult

    data object Applied : IssueWriteResult
}

/** Host RPC seam for Forge Issues (`issue_search`, `issue_get`, `issue_comments`, `issue_write`). */
interface IssuesHostCalls {
    suspend fun searchIssues(
        environmentId: String,
        cwd: String,
        input: IssueSearchInput = IssueSearchInput(),
        threadId: String? = null,
    ): CoreValueResult<IssueSearchPage>

    suspend fun getIssue(
        environmentId: String,
        cwd: String,
        issue: IssueRef,
        threadId: String? = null,
    ): CoreValueResult<IssueDetail>

    suspend fun listIssueComments(
        environmentId: String,
        cwd: String,
        issue: IssueRef,
        page: Int = 0,
        threadId: String? = null,
    ): CoreValueResult<IssueCommentPage>

    suspend fun writeIssue(
        environmentId: String,
        cwd: String,
        issue: IssueRef,
        input: IssueWriteInput,
        expectedAccountId: String? = null,
        threadId: String? = null,
    ): CoreValueResult<IssueWriteResult>
}
