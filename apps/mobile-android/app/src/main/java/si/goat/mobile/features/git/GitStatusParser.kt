package si.goat.mobile.features.git

import org.json.JSONArray
import org.json.JSONObject

/** An action's answer names no folder; keep the one [previous] was read from so live updates keep following it. */
internal fun GitThreadStatusSnapshot.keepingFolderOf(previous: GitThreadStatusSnapshot?): GitThreadStatusSnapshot =
    if (cwd == null && previous?.cwd != null) copy(cwd = previous.cwd) else this

/** Reads `goat2_contracts::GitStatusResult`, shared by the status RPCs and the `vcs_status_changed` push. */
internal object GitStatusParser {

    fun parse(obj: JSONObject): GitThreadStatusSnapshot {
        val wt = obj.optJSONObject("workingTree")
        val filesArr = wt?.optJSONArray("files") ?: obj.optJSONArray("files") ?: JSONArray()
        val files = buildList(filesArr.length()) {
            for (i in 0 until filesArr.length()) {
                val f = filesArr.optJSONObject(i) ?: continue
                val path = f.optString("path").ifBlank { continue }
                add(GitChangedFile(path, f.optInt("insertions", 0), f.optInt("deletions", 0)))
            }
        }
        val pr = obj.optJSONObject("pr")?.let { p ->
            p.optInt("number", 0).takeIf { it > 0 }?.let { num ->
                GitBranchPrInfo(num, p.optString("state", "open"), p.text("url"))
            }
        }
        val branch = obj.text("refName") ?: obj.text("branch")
        val scp = obj.optJSONObject("sourceControlProvider")
        val repoHost = obj.optString("repositoryHost").ifBlank {
            scp?.optString("host").orEmpty().ifBlank {
                scp?.optString("baseUrl").orEmpty().removePrefix("https://").removePrefix("http://").substringBefore('/').ifBlank { null }
            }
        }
        return GitThreadStatusSnapshot(
            isRepo = obj.optBoolean("isRepo", true),
            refName = branch,
            threadBranch = obj.text("threadBranch") ?: branch,
            isDefaultRef = obj.optBoolean("isDefaultRef", obj.optBoolean("isDefaultBranch", false)),
            hasPrimaryRemote = obj.optBoolean("hasPrimaryRemote", obj.optBoolean("hasRemote", true)),
            hasUpstream = obj.optBoolean("hasUpstream", false),
            aheadCount = obj.optInt("aheadCount", obj.optInt("ahead", 0)),
            behindCount = obj.optInt("behindCount", obj.optInt("behind", 0)),
            aheadOfDefaultCount = if (obj.has("aheadOfDefaultCount") && !obj.isNull("aheadOfDefaultCount")) obj.optInt("aheadOfDefaultCount") else null,
            hasWorkingTreeChanges = obj.optBoolean("hasWorkingTreeChanges", wt?.optBoolean("hasChanges", files.isNotEmpty()) ?: files.isNotEmpty()),
            workingTreeFiles = files,
            pr = pr,
            sourceControlProviderKind = providerKind(scp?.optString("kind")),
            cwd = obj.text("cwd"),
            worktreePath = obj.text("worktreePath") ?: wt?.text("rootPath"),
            repositoryHost = repoHost,
            repositoryName = obj.optString("repositoryName").ifBlank { scp?.optString("repository").orEmpty().ifBlank { null } },
            pendingPublish = obj.optJSONObject("publishPending")?.let(::pendingPublish),
        )
    }

    private fun pendingPublish(obj: JSONObject): GitPublishRequest? {
        return GitPublishRequest(
            repository = obj.text("repository") ?: return null,
            account = obj.text("expectedAccount") ?: return null,
            isPrivate = obj.optString("visibility") != "public",
            remoteName = obj.text("remoteName") ?: "origin",
            protocol = obj.text("protocol") ?: "ssh",
        )
    }

    private fun providerKind(raw: String?): GitSourceControlProviderKind =
        when (raw?.trim()?.lowercase()?.replace('-', '_')) {
            "github", null, "" -> GitSourceControlProviderKind.GITHUB
            "gitlab" -> GitSourceControlProviderKind.GITLAB
            "bitbucket" -> GitSourceControlProviderKind.BITBUCKET
            "forgejo", "gitea" -> GitSourceControlProviderKind.FORGEJO
            "azure_devops", "azuredevops" -> GitSourceControlProviderKind.AZURE_DEVOPS
            "gitcafe" -> GitSourceControlProviderKind.GITCAFE
            "cursor_origin", "cursororigin" -> GitSourceControlProviderKind.CURSOR_ORIGIN
            "default" -> GitSourceControlProviderKind.DEFAULT
            else -> GitSourceControlProviderKind.UNKNOWN
        }

    /**
     * [obj] as the new status of a screen that shows [previous]. The wire has no folder, permissions or thread state,
     * so those stay as they were.
     */
    fun mergeInto(previous: GitThreadStatusSnapshot, obj: JSONObject): GitThreadStatusSnapshot {
        val next = parse(obj)
        return next.copy(
            cwd = next.cwd ?: previous.cwd,
            worktreePath = next.worktreePath ?: previous.worktreePath,
            showLocalWorkspace = previous.showLocalWorkspace,
            hasRunningTurn = previous.hasRunningTurn,
            capabilities = previous.capabilities,
            repositoryHost = next.repositoryHost ?: previous.repositoryHost,
            repositoryName = next.repositoryName ?: previous.repositoryName,
        )
    }

    /** A non-blank string; JSON null is null (Android's optString would answer "null"). */
    private fun JSONObject.text(key: String): String? =
        if (isNull(key)) null else optString(key).ifBlank { null }
}
