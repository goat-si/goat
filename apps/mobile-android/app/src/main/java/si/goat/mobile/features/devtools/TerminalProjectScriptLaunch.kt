package si.goat.mobile.features.devtools

import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import java.util.concurrent.ConcurrentHashMap

/**
 * Target key for staged one-shot terminal launches.
 * 1:1 mirror of RN `PendingTerminalLaunchTarget`
 * (`apps/mobile/src/features/terminal/terminalLaunchContext.ts:9-13`).
 */
data class PendingTerminalLaunchTarget(
    val environmentId: String,
    val threadId: String,
    val terminalId: String,
)

/**
 * One-shot launch metadata (cwd, worktreePath, env, initialInput, title, stopOnSettle) staged
 * before navigating to `TerminalScreen`.
 * 1:1 mirror of RN `PendingTerminalLaunch`
 * (`apps/mobile/src/features/terminal/terminalLaunchContext.ts:15-22`).
 */
data class PendingTerminalLaunch(
    val cwd: String,
    val worktreePath: String? = null,
    val env: Map<String, String> = emptyMap(),
    val initialInput: String? = null,
    val title: String? = null,
    val stopOnSettle: Boolean = false,
)

/** Resolved launch parameters for a `GoatTerminalTarget.ProjectScript` open. */
internal data class ResolvedProjectScriptLaunch(
    val cwd: String? = null,
    val worktreePath: String? = null,
    val title: String,
    val terminalId: String? = null,
    val initialInput: String? = null,
)

internal data class ParsedProjectScript(
    val id: String,
    val name: String,
    val command: String,
)

private val pendingTerminalLaunches = ConcurrentHashMap<String, PendingTerminalLaunch>()

private fun pendingTerminalLaunchKey(target: PendingTerminalLaunchTarget): String {
    val env = target.environmentId.trim()
    val rawTid = HostScopedThreadId.parse(target.threadId).threadId.trim()
    val tid = target.terminalId.trim()
    return "$env:$rawTid:$tid"
}

/**
 * 1:1 port of RN `stagePendingTerminalLaunch`
 * (`apps/mobile/src/features/terminal/terminalLaunchContext.ts:39-51`).
 */
fun stagePendingTerminalLaunch(
    target: PendingTerminalLaunchTarget,
    launch: PendingTerminalLaunch,
) {
    pendingTerminalLaunches[pendingTerminalLaunchKey(target)] = PendingTerminalLaunch(
        cwd = launch.cwd,
        worktreePath = launch.worktreePath,
        env = launch.env.toMap(),
        initialInput = launch.initialInput,
        title = launch.title,
        stopOnSettle = launch.stopOnSettle,
    )
}

/**
 * 1:1 port of RN `takePendingTerminalLaunch`
 * (`apps/mobile/src/features/terminal/terminalLaunchContext.ts:53-63`).
 */
fun takePendingTerminalLaunch(target: PendingTerminalLaunchTarget): PendingTerminalLaunch? =
    pendingTerminalLaunches.remove(pendingTerminalLaunchKey(target))

internal fun clearPendingTerminalLaunchesForTest() {
    pendingTerminalLaunches.clear()
}

/**
 * Leading space omits scripts from Bash (`ignorespace`/`ignoreboth`), zsh (`HIST_IGNORE_SPACE`),
 * and fish history, and trailing `\r` submits the command.
 * 1:1 port of RN `projectScriptTerminalInput` (`packages/shared/src/projectScripts.ts:130-132`).
 */
fun projectScriptTerminalInput(command: String): String = " $command\r"

/**
 * Parses a matching project script entry from repository `goat.json` content, supporting explicit
 * `id`, synthetic `goat-file-setup` (`runOnWorktreeCreate == true`, RN `projectScripts.ts:47-61`),
 * and exact `name` match when `id` is omitted.
 */
internal fun parseProjectScriptFromGoatJson(
    rawJson: String,
    scriptId: String,
): ParsedProjectScript? {
    val cleanTarget = scriptId.trim()
    if (cleanTarget.isEmpty()) return null
    val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
    val arr = root.optJSONArray("scripts") ?: return null
    var setupIndex = 0
    var nameFallback: ParsedProjectScript? = null
    for (i in 0 until arr.length()) {
        val obj = arr.optJSONObject(i) ?: continue
        val command = if (obj.isNull("command")) "" else obj.optString("command", "").trim()
        if (command.isEmpty()) continue
        val rawId = if (obj.isNull("id")) "" else obj.optString("id", "").trim()
        val name = if (obj.isNull("name")) "" else obj.optString("name", "").trim()
        val isSetup = obj.optBoolean("runOnWorktreeCreate", false)
        val syntheticSetupId = if (isSetup) {
            setupIndex += 1
            if (setupIndex == 1) "goat-file-setup" else "goat-file-setup-$setupIndex"
        } else {
            null
        }
        val effectiveId = rawId.ifEmpty { syntheticSetupId ?: name }
        if (rawId == cleanTarget || syntheticSetupId == cleanTarget) {
            return ParsedProjectScript(
                id = effectiveId,
                name = name.ifEmpty { effectiveId },
                command = command,
            )
        }
        if (rawId.isEmpty() && nameFallback == null && name.equals(cleanTarget, ignoreCase = true)) {
            nameFallback = ParsedProjectScript(id = effectiveId, name = name, command = command)
        }
    }
    return nameFallback
}

internal suspend fun resolveProjectScriptLaunch(
    client: GoatCoreClient,
    effectiveThreadKey: String,
    targetEnvironmentId: String?,
    rawThreadId: String,
    scriptId: String,
): ResolvedProjectScriptLaunch {
    val cleanScriptId = scriptId.trim()
    val staged = takePendingTerminalLaunch(
        PendingTerminalLaunchTarget(
            environmentId = targetEnvironmentId.orEmpty(),
            threadId = rawThreadId,
            terminalId = cleanScriptId,
        ),
    )
    if (staged != null) {
        return ResolvedProjectScriptLaunch(
            cwd = staged.cwd.normalizedWorkspaceRootOrNull(),
            worktreePath = staged.worktreePath.normalizedTerminalPathOrNull(),
            title = staged.title?.trim()?.takeIf { it.isNotEmpty() } ?: cleanScriptId.ifEmpty { "Shell" },
            terminalId = null,
            initialInput = staged.initialInput?.takeIf { it.isNotEmpty() },
        )
    }
    if (cleanScriptId.isNotEmpty()) {
        val preview = runCatching { client.loadFilePreview(effectiveThreadKey, "goat.json", 1, 200) }.getOrNull()
        val content = (preview as? CoreValueResult.Success)
            ?.value
            ?.slice
            ?.lines
            ?.joinToString("\n") { it.text }
            .orEmpty()
        if (content.isNotBlank()) {
            parseProjectScriptFromGoatJson(content, cleanScriptId)?.let { parsed ->
                return ResolvedProjectScriptLaunch(
                    cwd = null,
                    worktreePath = null,
                    title = parsed.name.ifBlank { cleanScriptId },
                    terminalId = null,
                    initialInput = projectScriptTerminalInput(parsed.command),
                )
            }
        }
    }
    return ResolvedProjectScriptLaunch(
        cwd = null,
        worktreePath = null,
        title = cleanScriptId.ifEmpty { "Shell" },
        terminalId = null,
        initialInput = null,
    )
}
