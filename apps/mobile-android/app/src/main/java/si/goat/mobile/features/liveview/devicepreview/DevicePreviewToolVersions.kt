package si.goat.mobile.features.liveview.devicepreview

import android.content.res.Resources
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.overlay.resolve

/**
 * Host tool version snapshot (packages/contracts/src/device.ts:137-148).
 */
data class DeviceToolVersion(
    val requiredVersion: String,
    val installedVersions: List<String> = emptyList(),
    val runningVersion: String? = null,
)

data class DeviceToolVersions(
    val hub: DeviceToolVersion,
    val agent: DeviceToolVersion = DeviceToolVersion(requiredVersion = ""),
)

/**
 * Device host status (packages/contracts/src/device.ts:170-178).
 */
enum class DeviceHostStatus {
    DISABLED,
    IDLE,
    INSTALLING,
    STARTING,
    READY,
    FAILED,
}

data class DeviceHostStatusEntry(
    val status: DeviceHostStatus,
    val detail: String? = null,
)

/**
 * Device host summary (packages/contracts/src/device.ts:150-168).
 */
data class DeviceHostSummary(
    val id: String,
    val label: String,
    val tools: DeviceToolVersions? = null,
    val toolInspectionError: String? = null,
)

/**
 * Host capabilities, host summaries, and per-host statuses carried by RN `DeviceServiceState`
 * (`packages/contracts/src/device.ts:199-207`, `DevicePreviewRouteScreen.tsx:168-215`).
 */
data class DevicePreviewHostState(
    val supportsHostRetry: Boolean = false,
    val supportsToolInspection: Boolean = false,
    val hosts: List<DeviceHostSummary> = emptyList(),
    val hostStatuses: Map<String, DeviceHostStatusEntry> = emptyMap(),
)

data class DeviceToolVersionLine(
    val name: Wave11FText,
    val installedVersions: List<String>,
    val requiredVersion: String,
    val runningVersion: String?,
)

/**
 * Structured inspection result for RN's "Device tool versions" alert
 * (`DevicePreviewRouteScreen.tsx:198-214`, `packages/client-runtime/src/state/device.ts:96-125`).
 */
data class DeviceToolVersionsReport(
    val ownership: Wave11FText,
    val policy: Wave11FText,
    val uncheckedLabel: Wave11FText?,
    val versionLines: List<DeviceToolVersionLine>,
    val detail: String,
) {
    fun format(resources: Resources): String = formatWith(
        resolveText = { it.resolve(resources) },
        stringById = { resources.getString(it) },
    )

    @Composable
    fun resolveMessage(): String {
        val ownershipText = ownership.resolve()
        val policyText = policy.resolve()
        val uncheckedText = uncheckedLabel?.resolve()
        val lineNames = versionLines.map { it.name.resolve() }
        val noneWord = stringResource(R.string.w11f_device_tools_none)
        val installedWord = stringResource(R.string.w11f_device_tools_installed_word)
        val requiredWord = stringResource(R.string.w11f_device_tools_required_word)
        val runningWord = stringResource(R.string.w11f_device_tools_running_word)
        return assembleDeviceToolVersionsMessage(
            ownership = ownershipText,
            policy = policyText,
            uncheckedLabel = uncheckedText,
            lineNames = lineNames,
            versionLines = versionLines,
            noneWord = noneWord,
            installedWord = installedWord,
            requiredWord = requiredWord,
            runningWord = runningWord,
            detail = detail,
        )
    }

    private fun formatWith(
        resolveText: (Wave11FText) -> String,
        stringById: (Int) -> String,
    ): String = assembleDeviceToolVersionsMessage(
        ownership = resolveText(ownership),
        policy = resolveText(policy),
        uncheckedLabel = uncheckedLabel?.let(resolveText),
        lineNames = versionLines.map { resolveText(it.name) },
        versionLines = versionLines,
        noneWord = stringById(R.string.w11f_device_tools_none),
        installedWord = stringById(R.string.w11f_device_tools_installed_word),
        requiredWord = stringById(R.string.w11f_device_tools_required_word),
        runningWord = stringById(R.string.w11f_device_tools_running_word),
        detail = detail,
    )
}

/**
 * Port of `deviceToolUpdatePolicy` (`packages/client-runtime/src/state/device.ts:112-123`).
 */
fun deviceToolUpdatePolicyText(tools: DeviceToolVersions?): Wave11FText {
    if (tools == null) return Wave11FText.Res(R.string.w11f_device_tools_policy_unchecked)
    val outdated = listOf(tools.hub, tools.agent).any { tool ->
        tool.requiredVersion.isNotEmpty() &&
            tool.installedVersions.isNotEmpty() &&
            tool.requiredVersion !in tool.installedVersions
    }
    return Wave11FText.Res(
        if (outdated) R.string.w11f_device_tools_policy_update_pending
        else R.string.w11f_device_tools_policy_auto,
    )
}

/**
 * Port of `deviceToolVersionLabels` entry selection (`packages/client-runtime/src/state/device.ts:96-110`).
 */
fun deviceToolVersionLines(tools: DeviceToolVersions?): List<DeviceToolVersionLine> {
    if (tools == null) return emptyList()
    val lines = mutableListOf(
        DeviceToolVersionLine(
            name = Wave11FText.Res(R.string.w11f_device_tools_hub_name),
            installedVersions = tools.hub.installedVersions,
            requiredVersion = tools.hub.requiredVersion,
            runningVersion = tools.hub.runningVersion,
        ),
    )
    val hasAgent = tools.agent.requiredVersion.isNotEmpty() ||
        tools.agent.installedVersions.isNotEmpty() ||
        tools.agent.runningVersion != null
    if (hasAgent) {
        lines += DeviceToolVersionLine(
            name = Wave11FText.Res(R.string.w11f_device_tools_agent_name),
            installedVersions = tools.agent.installedVersions,
            requiredVersion = tools.agent.requiredVersion,
            runningVersion = tools.agent.runningVersion,
        )
    }
    return lines
}

/**
 * Builds the "Device tool versions" dialog report for [hostId] (RN `DevicePreviewRouteScreen.tsx:198-214`).
 */
fun buildDeviceToolVersionsReport(
    hostState: DevicePreviewHostState,
    hostId: String?,
): DeviceToolVersionsReport {
    val host = hostId?.let { id -> hostState.hosts.firstOrNull { it.id == id } }
    val tools = host?.tools
    val detail = host?.toolInspectionError
        ?: hostId?.let { hostState.hostStatuses[it]?.detail }
        ?: ""
    return DeviceToolVersionsReport(
        ownership = Wave11FText.Res(R.string.w11f_device_tools_ownership),
        policy = deviceToolUpdatePolicyText(tools),
        uncheckedLabel = if (tools == null) Wave11FText.Res(R.string.w11f_device_tools_not_checked) else null,
        versionLines = deviceToolVersionLines(tools),
        detail = detail,
    )
}

/**
 * RN `DevicePreviewRouteScreen.tsx:132-134`: auto-close only when focused, devices have loaded, and
 * this thread has zero previews.
 */
fun shouldAutoCloseDevicePreview(
    isFocused: Boolean,
    hasLoadedDevices: Boolean,
    threadPreviewCount: Int,
): Boolean = isFocused && hasLoadedDevices && threadPreviewCount == 0

private fun assembleDeviceToolVersionsMessage(
    ownership: String,
    policy: String,
    uncheckedLabel: String?,
    lineNames: List<String>,
    versionLines: List<DeviceToolVersionLine>,
    noneWord: String,
    installedWord: String,
    requiredWord: String,
    runningWord: String,
    detail: String,
): String = buildString {
    append(ownership)
    append('\n')
    append('\n')
    append(policy)
    append('\n')
    append('\n')
    if (uncheckedLabel != null) {
        append(uncheckedLabel)
    } else {
        val commaSep = buildString {
            append(',')
            append(' ')
        }
        versionLines.forEachIndexed { index, line ->
            if (index > 0) append('\n')
            val installed = if (line.installedVersions.isNotEmpty()) {
                line.installedVersions.joinToString(separator = commaSep)
            } else {
                noneWord
            }
            append(lineNames[index])
            append(':')
            append(' ')
            append(installedWord)
            append(' ')
            append(installed)
            append(';')
            append(' ')
            append(requiredWord)
            append(' ')
            append(line.requiredVersion)
            val running = line.runningVersion
            if (!running.isNullOrEmpty()) {
                append(';')
                append(' ')
                append(runningWord)
                append(' ')
                append(running)
            }
            append('.')
        }
    }
    append('\n')
    append(detail)
}
