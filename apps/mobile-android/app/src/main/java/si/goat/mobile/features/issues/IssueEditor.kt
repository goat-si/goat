package si.goat.mobile.features.issues

/** What the edit sheet of one issue holds. [original] is the issue as it was when the sheet opened. */
data class IssueEditorState(
    val original: IssueDetail,
    val title: String,
    val body: String,
    val labels: List<String>,
    val assignees: List<String>,
    /** The account may change labels and assignees. */
    val canEditMetadata: Boolean = false,
    val query: String = "",
    val labelOptions: List<String> = emptyList(),
    val assigneeOptions: List<String> = emptyList(),
    val optionsTruncated: Boolean = false,
    val isLoadingOptions: Boolean = false,
    val error: String? = null,
) {
    /**
     * The computer sends only the start of a long description. Saving that text would cut off the rest, so it cannot be edited.
     */
    val canEditBody: Boolean get() = !original.bodyTruncated

    /** Only the changed fields, so a save never undoes what somebody else changed meanwhile. Null when nothing changed. */
    val change: IssueWriteInput.Update?
        get() = IssueWriteInput.Update(
            title = title.trim().takeIf { it.isNotEmpty() && it != original.title },
            body = body.takeIf { canEditBody && it != original.body },
            labels = labels.takeIf { canEditMetadata && !sameNames(it, original.labels.map(IssueLabel::name)) },
            assignees = assignees.takeIf { canEditMetadata && !sameNames(it, original.assignees.map(IssueActor::login)) },
        ).takeIf { it != IssueWriteInput.Update() }

    /** Closing now would lose something, also a title that was emptied and cannot be saved. */
    val hasEdits: Boolean get() = change != null || title != original.title

    val canSave: Boolean get() = title.isNotBlank() && change != null

    private fun sameNames(one: List<String>, other: List<String>) = one.toSet() == other.toSet()

    companion object {
        /** The most labels or assignees one write takes (goat2_contracts::IssueWriteInput). */
        const val MAX_NAMES = 30
        const val MAX_TITLE = 1024
        const val MAX_BODY = 65_536
        const val MAX_QUERY = 100

        fun of(detail: IssueDetail, canEditMetadata: Boolean) = IssueEditorState(
            original = detail,
            title = detail.title,
            body = detail.body,
            labels = detail.labels.map { it.name },
            assignees = detail.assignees.map { it.login },
            canEditMetadata = canEditMetadata,
        )
    }
}

/** This issue with a saved [change]. The next edit then starts from it even when reading the issue again fails. */
internal fun IssueDetail.with(change: IssueWriteInput.Update): IssueDetail = copy(
    title = change.title ?: title,
    body = change.body ?: body,
    labels = change.labels?.map { name -> labels.firstOrNull { it.name == name } ?: IssueLabel(name, color = "6e7681") } ?: labels,
    assignees = change.assignees?.map { login -> assignees.firstOrNull { it.login == login } ?: IssueActor(login) } ?: assignees,
)

/** [name] taken out of the list, or added while there is room for it. */
internal fun List<String>.toggled(name: String): List<String> = when {
    name in this -> this - name
    size >= IssueEditorState.MAX_NAMES -> this
    else -> this + name
}

/** The labels and people a new issue starts with. It exists only when the account may set them. */
data class NewIssueMetadata(
    val labels: List<String> = emptyList(),
    val assignees: List<String> = emptyList(),
    val query: String = "",
    val labelOptions: List<String> = emptyList(),
    val assigneeOptions: List<String> = emptyList(),
    val optionsTruncated: Boolean = false,
    val isLoadingOptions: Boolean = false,
    val error: String? = null,
)
