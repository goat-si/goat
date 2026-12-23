package si.goat.mobile.features.git

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import java.net.URLDecoder
import java.util.Locale
import java.util.UUID
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.hostCallNotAttached
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult

/** Closed intent matching `goat2_contracts::GitCwdOnlyIntent`. */
enum class GitCwdOnlyIntent(val wireValue: String) {
    LOCAL_DRAFT("local_draft"),
    PROJECT("project"),
}

/** Mirrors `goat2_contracts::GitApplyPatchAction` (`stage`, `unstage`, `revert`, `reapply`). */
enum class GitApplyPatchAction(val wireValue: String) {
    STAGE("stage"),
    UNSTAGE("unstage"),
    REVERT("revert"),
    REAPPLY("reapply"),
    ;

    companion object {
        fun fromWire(raw: String?): GitApplyPatchAction = when (raw?.trim()?.lowercase(Locale.ROOT)) {
            "unstage" -> UNSTAGE
            "revert" -> REVERT
            "reapply" -> REAPPLY
            else -> STAGE
        }
    }
}

/** Answer to `git_init` (`goat2_contracts::GitInitResult`). */
data class GitInitResult(val cwd: String)

/** Answer to `git_apply_patch` (`goat2_contracts::GitApplyPatchResult`). */
data class GitApplyPatchResult(
    val action: GitApplyPatchAction,
    val files: List<String>,
)

/** Host calls behind the Git Init banner and the diff viewer's hunk actions. */
interface GitInitPatchHostCalls {
    suspend fun gitInit(
        environmentId: String,
        threadId: String? = null,
        explicitCwd: String? = null,
        cwdOnlyIntent: GitCwdOnlyIntent? = null,
    ): CoreValueResult<GitInitResult>

    suspend fun gitApplyPatch(
        environmentId: String,
        threadId: String? = null,
        patch: String,
        action: GitApplyPatchAction,
        explicitCwd: String? = null,
        cwdOnlyIntent: GitCwdOnlyIntent? = null,
    ): CoreValueResult<GitApplyPatchResult>
}

/** The Git write calls [client] can make, or null when it reaches no real host (previews, unbound clients). */
internal fun gitInitPatchCallsFor(client: GoatCoreClient): GitInitPatchHostCalls? {
    if (client is GitInitPatchHostCalls) return client
    if (!LiveHostRuntimeRegistry.reachesLiveHosts(client)) return null
    return object : GitInitPatchHostCalls {
        private fun live() = LiveHostRuntimeRegistry.resolve(client)?.let(::LiveGitInitPatchCalls)

        override suspend fun gitInit(environmentId: String, threadId: String?, explicitCwd: String?, cwdOnlyIntent: GitCwdOnlyIntent?) =
            live()?.gitInit(environmentId, threadId, explicitCwd, cwdOnlyIntent) ?: hostCallNotAttached()

        override suspend fun gitApplyPatch(
            environmentId: String,
            threadId: String?,
            patch: String,
            action: GitApplyPatchAction,
            explicitCwd: String?,
            cwdOnlyIntent: GitCwdOnlyIntent?,
        ) = live()?.gitApplyPatch(environmentId, threadId, patch, action, explicitCwd, cwdOnlyIntent) ?: hostCallNotAttached()
    }
}

/** EN/KO strings for Git Init & Hunk Patch UI actions. */
object GitInitPatchStrings {
    fun isKorean(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.lowercase(Locale.US) == "ko"

    fun initTitle(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "Git 저장소 초기화" else "Initialize Git repository"

    fun initSubtitle(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "이 작업 폴더에 새 Git 저장소를 만들어 변경 사항을 추적합니다."
        else "Create a new Git repository in this workspace folder to track changes."

    fun initAction(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "초기화" else "Initialize"

    fun patchActionLabel(action: GitApplyPatchAction, locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) {
            when (action) {
                GitApplyPatchAction.STAGE -> "스테이지"
                GitApplyPatchAction.UNSTAGE -> "스테이지 해제"
                GitApplyPatchAction.REVERT -> "되돌리기"
                GitApplyPatchAction.REAPPLY -> "다시 적용"
            }
        } else {
            when (action) {
                GitApplyPatchAction.STAGE -> "Stage hunk"
                GitApplyPatchAction.UNSTAGE -> "Unstage hunk"
                GitApplyPatchAction.REVERT -> "Revert hunk"
                GitApplyPatchAction.REAPPLY -> "Reapply hunk"
            }
        }
}

/**
 * Live phone-allowed `git_init` and `git_apply_patch` client over [LiveGoatCoreClientRuntime].
 * Strictly conforms to `crates/goat2-contracts/src/subscribe/closed_git.rs` and
 * `crates/goat2-contracts/src/forge/git.rs` (`GIT_APPLY_PATCH_MAX_BYTES = 1_048_576`).
 */
internal class LiveGitInitPatchCalls(
    private val runtime: LiveGoatCoreClientRuntime,
) : GitInitPatchHostCalls {
    private data class Route(
        val targetEnvId: String,
        val remoteNodeId: String?,
        val rawThreadId: String?,
        val transportEnvId: String,
        val machineRef: JSONObject?,
    )

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun isAbsolutePath(path: String?): Boolean {
        val p = path?.trim().orEmpty()
        return p.isNotEmpty() && p != "." &&
            (p.startsWith("/") || (p.length >= 3 && p[0].isLetter() && p[1] == ':' && (p[2] == '\\' || p[2] == '/')))
    }

    private fun resolveRoute(environmentId: String, threadId: String?): Route {
        val parsed = threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.parse(it, environmentId) }
        var targetEnv = parsed?.environmentId?.ifBlank { null } ?: environmentId
        var remoteNodeId: String? = null
        var rawTid = parsed?.threadId?.takeIf { it.isNotBlank() }
        if (rawTid != null && rawTid.startsWith(REMOTE_THREAD_PREFIX)) {
            val rest = rawTid.removePrefix(REMOTE_THREAD_PREFIX)
            val sep = rest.indexOf(':')
            if (sep in 1 until rest.lastIndex) {
                val decoded = runCatching { URLDecoder.decode(rest.substring(0, sep), "UTF-8") }
                    .getOrDefault(rest.substring(0, sep)).trim()
                val inner = rest.substring(sep + 1)
                if (decoded.isNotEmpty() && inner.isNotEmpty()) {
                    remoteNodeId = decoded
                    rawTid = inner
                    if (targetEnv.isBlank()) targetEnv = decoded
                }
            }
        }
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(targetEnv, remoteNodeId)
        return Route(targetEnv, remoteNodeId, rawTid, transportEnv ?: targetEnv, machineRef)
    }

    private fun resolveCwd(
        environmentId: String,
        threadId: String?,
        explicitCwd: String?,
        route: Route,
    ): String? {
        explicitCwd?.trim()?.takeIf(::isAbsolutePath)?.let { return it }
        if (route.rawThreadId != null) {
            val scoped = HostScopedThreadId.format(route.targetEnvId, route.rawThreadId)
            val summary = runtime.workspaceFlow.value.threads.firstOrNull { t ->
                t.id == scoped || t.id == threadId ||
                    (HostScopedThreadId.parse(t.id, t.environmentId).threadId == route.rawThreadId &&
                        (t.environmentId == route.targetEnvId || t.environmentId == environmentId || t.environmentId == route.remoteNodeId))
            }
            summary?.threadCwd?.trim()?.takeIf(::isAbsolutePath)?.let { return it }
            summary?.workspaceRoot?.trim()?.takeIf(::isAbsolutePath)?.let { return it }
            // These calls write: never guess another project's folder for a thread whose own is unknown.
            return null
        }
        val envProjects = runtime.frames.projectsForEnvironment(route.targetEnvId).ifEmpty {
            if (route.remoteNodeId == null) runtime.frames.projectsForEnvironment(route.transportEnvId) else emptyList()
        }
        return envProjects.firstOrNull()?.workspaceRoot?.trim()?.takeIf(::isAbsolutePath)
    }

    /** Initialize a Git repository in the workspace folder (`git_init`). */
    override suspend fun gitInit(
        environmentId: String,
        threadId: String?,
        explicitCwd: String?,
        cwdOnlyIntent: GitCwdOnlyIntent?,
    ): CoreValueResult<GitInitResult> {
        val route = resolveRoute(environmentId, threadId)
        val cwd = resolveCwd(environmentId, threadId, explicitCwd, route)
            ?: return CoreValueResult.Failure("Workspace root is unavailable for git_init.", isUnavailable = false)
        if (route.machineRef != null && route.rawThreadId == null) {
            return CoreValueResult.Failure(
                "Remote git_init requires a thread context on the target machine.",
                isUnavailable = true,
                errorCode = "invalid_request",
            )
        }
        val params = JSONObject().apply {
            put("cwd", cwd)
            route.rawThreadId?.let { put("threadId", it) }
            cwdOnlyIntent?.let { put("cwdOnlyIntent", it.wireValue) }
            route.machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(route.transportEnvId, METHOD_GIT_INIT, params, freshCid(), LiveGitHostCalls.GIT_ACTION_TIMEOUT_MS)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val inner = root.optJSONObject("gitInit") ?: root
                CoreValueResult.Success(GitInitResult(cwd = inner.optString("cwd").ifBlank { cwd }))
            }
        }
    }

    /** Stage, unstage, revert, or reapply a unified diff patch (`git_apply_patch`). */
    override suspend fun gitApplyPatch(
        environmentId: String,
        threadId: String?,
        patch: String,
        action: GitApplyPatchAction,
        explicitCwd: String?,
        cwdOnlyIntent: GitCwdOnlyIntent?,
    ): CoreValueResult<GitApplyPatchResult> {
        val byteLen = patch.toByteArray(Charsets.UTF_8).size
        if (patch.isEmpty() || byteLen > MAX_PATCH_BYTES) {
            return CoreValueResult.Failure(
                "Patch must be between 1 and $MAX_PATCH_BYTES bytes.",
                isUnavailable = false,
                errorCode = "invalid_request",
            )
        }
        val route = resolveRoute(environmentId, threadId)
        val cwd = resolveCwd(environmentId, threadId, explicitCwd, route)
            ?: return CoreValueResult.Failure("Workspace root is unavailable for git_apply_patch.", isUnavailable = false)
        if (route.machineRef != null && route.rawThreadId == null) {
            return CoreValueResult.Failure(
                "Remote git_apply_patch requires a thread context on the target machine.",
                isUnavailable = true,
                errorCode = "invalid_request",
            )
        }
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("patch", patch)
            put("action", action.wireValue)
            route.rawThreadId?.let { put("threadId", it) }
            cwdOnlyIntent?.let { put("cwdOnlyIntent", it.wireValue) }
            route.machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(route.transportEnvId, METHOD_GIT_APPLY_PATCH, params, freshCid(), LiveGitHostCalls.GIT_ACTION_TIMEOUT_MS)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val inner = root.optJSONObject("gitApplyPatch") ?: root
                val filesArr = inner.optJSONArray("files")
                val files = buildList(filesArr?.length() ?: 0) {
                    if (filesArr != null) {
                        for (i in 0 until filesArr.length()) {
                            filesArr.optString(i).trim().takeIf { it.isNotEmpty() }?.let(::add)
                        }
                    }
                }
                val parsedAction = if (inner.has("action")) GitApplyPatchAction.fromWire(inner.optString("action")) else action
                CoreValueResult.Success(GitApplyPatchResult(action = parsedAction, files = files))
            }
        }
    }

    companion object {
        private const val REMOTE_THREAD_PREFIX = "goat2-remote:"
        const val METHOD_GIT_INIT = "git_init"
        const val METHOD_GIT_APPLY_PATCH = "git_apply_patch"
        const val MAX_PATCH_BYTES = 1_048_576
    }
}

/** Recessed Precision card prompting Git initialization on a non-repo workspace folder. */
@Composable
fun GitInitBannerCard(
    locale: Locale? = null,
    isBusy: Boolean = false,
    onInitialize: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val config = LocalConfiguration.current
    val resolvedLocale = locale ?: remember(config) {
        if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    }
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = colors.card,
        border = BorderStroke(0.5.dp, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                text = GitInitPatchStrings.initTitle(resolvedLocale),
                style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
            )
            Text(
                text = GitInitPatchStrings.initSubtitle(resolvedLocale),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                Button(onClick = onInitialize, enabled = !isBusy) {
                    Text(GitInitPatchStrings.initAction(resolvedLocale))
                }
            }
        }
    }
}

/** Compact monochrome hunk patch action row (`stage` / `unstage` / `revert` / `reapply`). */
@Composable
fun GitPatchActionBar(
    actions: List<GitApplyPatchAction>,
    locale: Locale? = null,
    isBusy: Boolean = false,
    onAction: (GitApplyPatchAction) -> Unit,
    modifier: Modifier = Modifier,
) {
    val config = LocalConfiguration.current
    val resolvedLocale = locale ?: remember(config) {
        if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    }
    Row(modifier = modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        actions.forEach { action ->
            OutlinedButton(
                onClick = { onAction(action) },
                enabled = !isBusy,
                modifier = Modifier.weight(1f),
            ) {
                Text(GitInitPatchStrings.patchActionLabel(action, resolvedLocale))
            }
        }
    }
}
