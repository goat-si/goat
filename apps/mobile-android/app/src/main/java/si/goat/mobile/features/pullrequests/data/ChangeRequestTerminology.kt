package si.goat.mobile.features.pullrequests.data

/**
 * ChangeRequestTerminology per source control kind: packages/goat2-client/src/forge-definitions/<kind>/definition.ts
 * (GitLab says MR and merge request; the other forges PR and pull request) and UNKNOWN_SOURCE_CONTROL_CLIENT
 * (forge-definitions/definition.ts:470-481) for a kind the app does not know.
 */
data class ChangeRequestTerminology(
    val shortLabel: String,
    val shortLabelWithArticle: String,
    val singular: String,
    val plural: String,
) {
    companion object {
        private val PULL_REQUEST = ChangeRequestTerminology("PR", "a PR", "pull request", "pull requests")
        private val MERGE_REQUEST = ChangeRequestTerminology("MR", "an MR", "merge request", "merge requests")
        val UNKNOWN = ChangeRequestTerminology("change request", "a change request", "change request", "change requests")

        private val PULL_REQUEST_KINDS = setOf("github", "azure-devops", "bitbucket", "cursor-origin", "forgejo", "gitcafe")

        fun forProvider(kind: String?): ChangeRequestTerminology = when (kind) {
            "gitlab" -> MERGE_REQUEST
            in PULL_REQUEST_KINDS -> PULL_REQUEST
            else -> UNKNOWN
        }
    }
}

/** Capitalises the first letter, as RN capitalizeTerm does for sentence starts. */
fun String.capitalizeTerm(): String = replaceFirstChar { it.uppercaseChar() }
