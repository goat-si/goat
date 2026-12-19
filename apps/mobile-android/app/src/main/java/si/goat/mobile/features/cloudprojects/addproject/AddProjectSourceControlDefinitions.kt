package si.goat.mobile.features.cloudprojects.addproject

import java.net.URI
import java.net.URLDecoder
import java.net.URLEncoder
import si.goat.mobile.core.AddProjectRemoteSourceStatus
import si.goat.mobile.core.AddProjectRepositoryInfo

/**
 * Built-in source control host metadata ported 1:1 from RN:
 * - packages/goat2-client/src/forge-definitions/registry.ts:12-16
 * - packages/goat2-client/src/forge-definitions/{github,cursor-origin,gitlab,gitcafe,forgejo,bitbucket,azure-devops}/definition.ts
 * - packages/client-runtime/src/operations/projects.ts:39-214,286-322
 */
enum class AddProjectCloneTransport { HTTPS, SSH }

data class AddProjectSourceControlDefinition(
    val kind: String,
    val label: String,
    val pickerLabel: String,
    val repositoryPathHint: String,
    val publicHost: String?,
    val defaultCloneTransport: AddProjectCloneTransport,
    val supportsNewRepositoryOwner: Boolean,
    val requiresAccountForPublish: Boolean = false,
)

/**
 * Display order mirrors `builtInSourceControlDefinitions`
 * (packages/goat2-client/src/forge-definitions/registry.ts:13-15).
 */
val ADD_PROJECT_SOURCE_CONTROL_DEFINITIONS: List<AddProjectSourceControlDefinition> = listOf(
    AddProjectSourceControlDefinition(
        kind = "github",
        label = "GitHub",
        pickerLabel = "GitHub",
        repositoryPathHint = "owner/repo",
        publicHost = "github.com",
        defaultCloneTransport = AddProjectCloneTransport.HTTPS,
        supportsNewRepositoryOwner = true,
    ),
    AddProjectSourceControlDefinition(
        kind = "cursor-origin",
        label = "Cursor Origin",
        pickerLabel = "Cursor Origin",
        repositoryPathHint = "owner/repo",
        publicHost = "origin.cursor.com",
        defaultCloneTransport = AddProjectCloneTransport.HTTPS,
        supportsNewRepositoryOwner = true,
    ),
    AddProjectSourceControlDefinition(
        kind = "gitlab",
        label = "GitLab",
        pickerLabel = "GitLab",
        repositoryPathHint = "group/project",
        publicHost = "gitlab.com",
        defaultCloneTransport = AddProjectCloneTransport.SSH,
        supportsNewRepositoryOwner = true,
    ),
    AddProjectSourceControlDefinition(
        kind = "gitcafe",
        label = "GitCafe",
        pickerLabel = "GitCafe",
        repositoryPathHint = "owner/repo",
        publicHost = "git.cafe",
        defaultCloneTransport = AddProjectCloneTransport.SSH,
        supportsNewRepositoryOwner = true,
        requiresAccountForPublish = true,
    ),
    AddProjectSourceControlDefinition(
        kind = "forgejo",
        label = "Forgejo",
        pickerLabel = "Forgejo / Gitea",
        repositoryPathHint = "owner/repo",
        publicHost = "codeberg.org",
        defaultCloneTransport = AddProjectCloneTransport.HTTPS,
        supportsNewRepositoryOwner = true,
        requiresAccountForPublish = true,
    ),
    AddProjectSourceControlDefinition(
        kind = "bitbucket",
        label = "Bitbucket",
        pickerLabel = "Bitbucket",
        repositoryPathHint = "workspace/repository",
        publicHost = "bitbucket.org",
        defaultCloneTransport = AddProjectCloneTransport.SSH,
        supportsNewRepositoryOwner = false,
    ),
    AddProjectSourceControlDefinition(
        kind = "azure-devops",
        label = "Azure DevOps",
        pickerLabel = "Azure DevOps",
        repositoryPathHint = "project/repository",
        publicHost = null,
        defaultCloneTransport = AddProjectCloneTransport.SSH,
        supportsNewRepositoryOwner = false,
    ),
)

private val DEFINITIONS_BY_KIND: Map<String, AddProjectSourceControlDefinition> =
    ADD_PROJECT_SOURCE_CONTROL_DEFINITIONS.associateBy { it.kind }

fun findSourceControlDefinition(kind: String?): AddProjectSourceControlDefinition? =
    kind?.let { DEFINITIONS_BY_KIND[it] }

/** RN: packages/client-runtime/src/operations/projects.ts:94-98. */
fun parseAddProjectRemoteSource(value: String?): String =
    value?.let { findSourceControlDefinition(it)?.kind } ?: "url"

/** RN: packages/client-runtime/src/operations/projects.ts:80-82. */
fun addProjectRemoteSourceLabel(source: String): String =
    if (source == "url") "Git URL" else findSourceControlDefinition(source)?.pickerLabel ?: "source control"

/** RN: packages/client-runtime/src/operations/projects.ts:84-86. */
fun addProjectRemoteSourcePathHint(source: String): String =
    if (source == "url") "URL" else findSourceControlDefinition(source)?.repositoryPathHint ?: "URL"

/** RN: packages/client-runtime/src/operations/projects.ts:88-92. */
fun addProjectRemoteSourceProvider(source: String): String? =
    if (source == "url") null else findSourceControlDefinition(source)?.kind

private val REPOSITORY_SHORTHAND =
    Regex("""^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})/[A-Za-z0-9._-]+(?:\.git)?$""")

private val INCOMPLETE_GITHUB_OWNER_PATH =
    Regex("""^[A-Za-z0-9](?:[A-Za-z0-9_-]{0,38})/+$""")

private const val INCOMPLETE_GITHUB_OWNER_REPOSITORY_MESSAGE =
    "Enter the full owner/repository name."

/** RN: packages/client-runtime/src/operations/projects.ts:106-113. */
fun defaultHostCloneUrl(repository: String): String? {
    val definition = ADD_PROJECT_SOURCE_CONTROL_DEFINITIONS.first()
    val host = definition.publicHost ?: return null
    val path = if (repository.endsWith(".git")) repository else "$repository.git"
    return if (definition.defaultCloneTransport == AddProjectCloneTransport.HTTPS) {
        "https://$host/$path"
    } else {
        "git@$host:$path"
    }
}

/** RN: packages/client-runtime/src/operations/projects.ts:125-132. */
fun githubIncompleteOwnerRepositoryMessage(source: String, input: String): String? {
    if (source != "github") return null
    if (!INCOMPLETE_GITHUB_OWNER_PATH.matches(input.trim())) return null
    return INCOMPLETE_GITHUB_OWNER_REPOSITORY_MESSAGE
}

/** RN: packages/client-runtime/src/operations/projects.ts:134-138. */
fun normalizePastedCloneUrl(input: String): String {
    val trimmed = input.trim()
    if (REPOSITORY_SHORTHAND.matches(trimmed)) {
        return defaultHostCloneUrl(trimmed) ?: trimmed
    }
    return repositoryUrlFromPage(trimmed) ?: trimmed
}

/** RN: packages/client-runtime/src/operations/projects.ts:140-146. */
fun getDefaultCloneUrl(provider: String?, url: String?, sshUrl: String?): String {
    val definition = findSourceControlDefinition(provider) ?: ADD_PROJECT_SOURCE_CONTROL_DEFINITIONS.first()
    return when (definition.defaultCloneTransport) {
        AddProjectCloneTransport.HTTPS -> url ?: sshUrl ?: ""
        AddProjectCloneTransport.SSH -> sshUrl ?: url ?: ""
    }
}

fun getDefaultCloneUrl(info: AddProjectRepositoryInfo): String {
    if (info.url != null || info.sshUrl != null) {
        return getDefaultCloneUrl(info.provider, info.url, info.sshUrl)
    }
    return info.defaultCloneUrl
}

data class AddProjectRemoteSourceReadinessEntry(
    val ready: Boolean,
    val hint: String?,
)

private val READY_SOURCE = AddProjectRemoteSourceReadinessEntry(ready = true, hint = null)
private val UNAVAILABLE_SOURCE = AddProjectRemoteSourceReadinessEntry(
    ready = false,
    hint = "Provider status unavailable. Open Source Control settings and rescan.",
)

/** RN: packages/client-runtime/src/operations/projects.ts:193-214. */
fun buildAddProjectRemoteSourceReadiness(
    statuses: List<AddProjectRemoteSourceStatus>?,
): (String) -> AddProjectRemoteSourceReadinessEntry {
    val byKind = statuses.orEmpty().associateBy { it.source }
    return { source ->
        if (source == "url") {
            READY_SOURCE
        } else {
            val status = byKind[source]
            when {
                status == null -> UNAVAILABLE_SOURCE
                status.ready -> READY_SOURCE
                else -> AddProjectRemoteSourceReadinessEntry(
                    ready = false,
                    hint = status.hint?.takeIf { it.isNotBlank() }
                        ?: "${status.label} is not authenticated. Open Source Control settings for setup guidance.",
                )
            }
        }
    }
}

/** RN: packages/client-runtime/src/operations/projects.ts:159-164. */
fun isSourceControlProviderOffered(
    offeredProviders: Map<String, Boolean>?,
    kind: String,
): Boolean = if (offeredProviders == null) false else (offeredProviders[kind] ?: true)

/** RN: packages/client-runtime/src/operations/projects.ts:166-185. */
fun sortAddProjectProviderSources(
    readiness: (String) -> AddProjectRemoteSourceReadinessEntry,
    offeredProviders: Map<String, Boolean>?,
): List<String> = ADD_PROJECT_SOURCE_CONTROL_DEFINITIONS
    .map { it.kind }
    .filter { isSourceControlProviderOffered(offeredProviders, it) }
    .sortedWith(
        compareByDescending<String> { readiness(it).ready }
            .thenBy { addProjectRemoteSourceLabel(it) },
    )

data class NewProjectPublishTarget(
    val kind: String,
    val label: String,
    val owner: String?,
)

/** RN: packages/client-runtime/src/operations/projects.ts:291-307. */
fun getNewProjectPublishTargets(
    statuses: List<AddProjectRemoteSourceStatus>?,
    offeredProviders: Map<String, Boolean>?,
): List<NewProjectPublishTarget> {
    val readiness = buildAddProjectRemoteSourceReadiness(statuses)
    val byKind = statuses.orEmpty().associateBy { it.source }
    return ADD_PROJECT_SOURCE_CONTROL_DEFINITIONS.mapNotNull { definition ->
        if (!isSourceControlProviderOffered(offeredProviders, definition.kind)) return@mapNotNull null
        if (!readiness(definition.kind).ready) return@mapNotNull null
        if (!definition.supportsNewRepositoryOwner) return@mapNotNull null
        val status = byKind[definition.kind] ?: return@mapNotNull null
        if (!status.canPublishPrivate) return@mapNotNull null
        val owner = status.owner?.takeIf { it.isNotBlank() }
        if (definition.requiresAccountForPublish && owner == null) return@mapNotNull null
        NewProjectPublishTarget(
            kind = definition.kind,
            label = definition.label,
            owner = owner,
        )
    }
}

/** RN: packages/client-runtime/src/operations/projects.ts:309-314. */
fun getNewProjectPublishTarget(
    targets: List<NewProjectPublishTarget>,
    kind: String?,
): NewProjectPublishTarget? = targets.firstOrNull { it.kind == kind } ?: targets.firstOrNull()

/** RN: packages/client-runtime/src/operations/projects.ts:316-322. */
fun getNewProjectRepository(target: NewProjectPublishTarget, workspaceRoot: String): String {
    val folderName = workspaceRoot.split('/', '\\').filter { it.isNotEmpty() }.lastOrNull().orEmpty()
    return if (!target.owner.isNullOrBlank()) "${target.owner}/$folderName" else folderName
}

// --- Repository page URL extraction (packages/goat2-client/src/forge-definitions/definition.ts:664-681) ---

private val GITHUB_PAGE_PATH = Regex("""^/([^/]+/[^/]+)/(?:tree|blob)/[^/]""")
private val GITLAB_PAGE_PATH = Regex("""^/([^/]+(?:/[^/]+)+?)/-/""")
private val BITBUCKET_PAGE_PATH = Regex("""^/([^/]+/[^/]+)/src/[^/]""")
private val FORGEJO_PAGE_PATH = Regex("""^/([^/]+(?:/[^/]+)+?)/src/(?:branch|tag|commit)/[^/]""")
private val GITCAFE_HOSTS = setOf("git.cafe", "staging.git.cafe")

private fun repositoryUrlFromPagePath(uri: URI, route: Regex): String? {
    val path = uri.rawPath ?: return null
    val repository = route.find(path)?.groupValues?.getOrNull(1)?.takeIf { it.isNotEmpty() } ?: return null
    val authority = uri.rawAuthority ?: return null
    return "${uri.scheme}://$authority/$repository"
}

private fun isGitHubHost(hostname: String): Boolean {
    val host = hostname.lowercase()
    return host == "github.com" || host.endsWith(".github.com") || host.split('.').contains("github")
}

private fun isBitbucketHost(hostname: String): Boolean {
    val host = hostname.lowercase()
    return host == "bitbucket.org" || host.endsWith(".bitbucket.org") || host.split('.').contains("bitbucket")
}

private fun isGitLabHost(hostname: String): Boolean {
    val host = hostname.lowercase()
    return host == "gitlab.com" || host == "altssh.gitlab.com" || host.split('.').contains("gitlab")
}

private fun isForgejoHost(hostname: String): Boolean {
    val host = hostname.lowercase()
    return host == "codeberg.org" || host.split('.').contains("forgejo") || host.split('.').contains("gitea")
}

/** RN: packages/goat2-client/src/forge-definitions/definition.ts:664-681. */
fun repositoryUrlFromPage(value: String): String? {
    val uri = runCatching { URI(value.trim()) }.getOrNull() ?: return null
    val scheme = uri.scheme?.lowercase() ?: return null
    if (scheme != "https" && scheme != "http") return null
    val hostname = uri.host?.lowercase() ?: return null
    val cleanPath = (uri.rawPath ?: "").trimEnd('/')
    return when {
        hostname in GITCAFE_HOSTS -> repositoryUrlFromPagePath(uri, GITHUB_PAGE_PATH)
        isForgejoHost(hostname) -> {
            if (cleanPath.endsWith(".git")) null else repositoryUrlFromPagePath(uri, FORGEJO_PAGE_PATH)
        }
        isGitHubHost(hostname) -> repositoryUrlFromPagePath(uri, GITHUB_PAGE_PATH)
        isGitLabHost(hostname) -> repositoryUrlFromPagePath(uri, GITLAB_PAGE_PATH)
        isBitbucketHost(hostname) -> repositoryUrlFromPagePath(uri, BITBUCKET_PAGE_PATH)
        cleanPath.endsWith(".git") -> null
        else -> {
            val candidates = listOfNotNull(
                repositoryUrlFromPagePath(uri, GITLAB_PAGE_PATH),
                repositoryUrlFromPagePath(uri, FORGEJO_PAGE_PATH)?.let { uri.toString() },
            ).distinct()
            if (candidates.size == 1 && candidates.first() != uri.toString()) candidates.first() else null
        }
    }
}

// --- Remote URL canonical repository key (packages/goat2-client/src/forge-definitions/git.ts) ---

private val GIT_SUFFIX = Regex("""\.git$""", RegexOption.IGNORE_CASE)
private val SCHEME_REMOTE = Regex("""^(?:ssh|https?|git)://""", RegexOption.IGNORE_CASE)
private val WINDOWS_DRIVE_PREFIX = Regex("""^[a-z]:""", RegexOption.IGNORE_CASE)
private val SCP_REMOTE =
    Regex("""^(?:[a-zA-Z0-9._-]+@)?(\[[0-9a-f:.]+]|[^@:/\\\s\[\]]+):/?([^/\s]+(?:/[^/\s]+)+)$""", RegexOption.IGNORE_CASE)
private val ALT_SSH_GITLAB = Regex("""^altssh\.gitlab\.com/(.+)$""")
private val CLOUD_SSH_BITBUCKET = Regex("""^(?:alt)?ssh\.bitbucket\.org/([^/]+/[^/]+)$""")
private val AZURE_SSH = Regex("""^(ssh\.dev\.azure\.com|vs-ssh\.visualstudio\.com)/v3/([^/]+)/([^/]+)/([^/]+)$""")

private fun canonicalRepositoryPath(path: String): String = path.split('/').joinToString("/") { segment ->
    runCatching {
        val decoded = URLDecoder.decode(segment.replace("+", "%2B"), "UTF-8").lowercase()
        URLEncoder.encode(decoded, "UTF-8").replace("+", "%20").lowercase()
    }.getOrDefault(segment.lowercase())
}

private fun parseGitRemoteRepository(value: String, keepGitSuffix: Boolean): Pair<String, String>? {
    val dropSuffix: (String) -> String = if (keepGitSuffix) { s -> s } else { s -> s.replace(GIT_SUFFIX, "") }
    val normalized = dropSuffix(value.trim().trimEnd('/')).lowercase()
    if (SCHEME_REMOTE.containsMatchIn(normalized)) {
        val uri = runCatching { URI(value.trim().lowercase()) }.getOrNull() ?: return null
        val host = uri.host?.takeIf { it.isNotEmpty() } ?: return null
        val segments = dropSuffix((uri.rawPath ?: "").trimEnd('/')).split('/').filter { it.isNotEmpty() }
        if (segments.size > 1) {
            return host to canonicalRepositoryPath(segments.joinToString("/"))
        }
        return null
    }
    if (WINDOWS_DRIVE_PREFIX.containsMatchIn(normalized)) return null
    val match = SCP_REMOTE.matchEntire(normalized) ?: return null
    val scpHost = match.groupValues[1]
    val scpPath = match.groupValues[2]
    return scpHost to canonicalRepositoryPath(scpPath)
}

/** RN: packages/goat2-client/src/forge-definitions/definition.ts:691-700 & git.ts:73-83. */
fun repositoryKeyFromRemote(remoteUrl: String): String {
    val parsed = parseGitRemoteRepository(remoteUrl, keepGitSuffix = false)
    val defaultKey = if (parsed != null) "${parsed.first}/${parsed.second}" else {
        remoteUrl.trim().trimEnd('/').replace(GIT_SUFFIX, "").lowercase()
    }
    val written = parseGitRemoteRepository(remoteUrl, keepGitSuffix = true) ?: return defaultKey
    val writtenKey = "${written.first}/${written.second}"
    ALT_SSH_GITLAB.matchEntire(writtenKey)?.let {
        return "gitlab.com/${it.groupValues[1]}".replace(GIT_SUFFIX, "")
    }
    CLOUD_SSH_BITBUCKET.matchEntire(writtenKey)?.let {
        return "bitbucket.org/${it.groupValues[1]}".replace(GIT_SUFFIX, "")
    }
    AZURE_SSH.matchEntire(writtenKey)?.let { match ->
        val host = match.groupValues[1]
        val org = match.groupValues[2]
        val proj = match.groupValues[3]
        val repo = match.groupValues[4]
        return if (host == "ssh.dev.azure.com") {
            "dev.azure.com/$org/$proj/_git/$repo"
        } else {
            "$org.visualstudio.com/$proj/_git/$repo"
        }
    }
    val host = written.first
    if (host == "dev.azure.com" || host.endsWith(".dev.azure.com") || host.endsWith(".visualstudio.com")) {
        return writtenKey
    }
    return defaultKey
}
