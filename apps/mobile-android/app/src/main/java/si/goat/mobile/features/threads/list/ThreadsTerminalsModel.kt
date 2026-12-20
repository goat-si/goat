package si.goat.mobile.features.threads.list

import java.net.URLDecoder
import java.net.URLEncoder
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.threads.ThreadsTerminalSummary

/** RN features/workspace/threadsTerminalsModel.ts:6. */
enum class TerminalStatusFilter {
    ALL,
    NEEDS_YOU,
    RUNNING,
    EXITED,
}

/** RN features/workspace/threadsTerminalsModel.ts:37-42. */
data class TerminalStatusCounts(
    val all: Int,
    val needsYou: Int,
    val running: Int,
    val exited: Int,
)

/** RN features/workspace/threadsTerminalsModel.ts:69-89. */
internal data class TerminalRowBadge(
    val kind: TerminalRosterStatus,
    val label: String,
)

/** Connected machine section in the Terminals roster (RN ThreadsTerminalsView.tsx:310-325). */
data class TerminalMachineGroup(
    val machine: FleetMachine,
    val sessions: List<ThreadsTerminalSummary>,
)

/** RN packages/goat2-client/src/threadIdentity.ts:11. */
private const val REMOTE_THREAD_ID_PREFIX = "goat2-remote:"

/** RN apps/mobile/src/lib/fleetMachineKey.ts:5. */
private const val FLEET_REMOTE_MACHINE_PREFIX = "goat2-fleet-remote:"

/**
 * Decodes `goat2-remote:<encoded nodeId>:<threadId>` into `(nodeId, threadId)`
 * (RN packages/goat2-client/src/threadIdentity.ts:19-31).
 */
internal fun decodeRemoteMachineThreadId(id: String): Pair<String, String>? {
    if (!id.startsWith(REMOTE_THREAD_ID_PREFIX)) return null
    val rest = id.removePrefix(REMOTE_THREAD_ID_PREFIX)
    val sep = rest.indexOf(':')
    if (sep <= 0 || sep == rest.lastIndex) return null
    val nodeId = runCatching { decodeUriComponent(rest.substring(0, sep)) }.getOrNull() ?: return null
    val threadId = rest.substring(sep + 1)
    return if (nodeId.isNotEmpty() && threadId.isNotEmpty()) nodeId to threadId else null
}

/** RN apps/mobile/src/lib/fleetMachineKey.ts:7-9. */
internal fun remoteMachineKey(environmentId: String, nodeId: String): String =
    "$FLEET_REMOTE_MACHINE_PREFIX${encodeUriComponent(environmentId)}:${encodeUriComponent(nodeId)}"

/** RN apps/mobile/src/lib/fleetMachineKey.ts:11-20. */
internal fun machineTransportId(key: String): String {
    if (!key.startsWith(FLEET_REMOTE_MACHINE_PREFIX)) return key
    val sep = key.indexOf(':', startIndex = FLEET_REMOTE_MACHINE_PREFIX.length)
    if (sep < 0) return key
    return runCatching {
        decodeUriComponent(key.substring(FLEET_REMOTE_MACHINE_PREFIX.length, sep))
    }.getOrDefault(key)
}

/** RN features/workspace/threadsTerminalsModel.ts:22-35. */
internal fun classifyTerminalStatus(summary: ThreadsTerminalSummary): TerminalRosterStatus =
    classifyTerminal(
        needsYou = summary.needsYou,
        status = summary.status.name.lowercase(),
        programState = summary.programState,
    )

/** RN features/workspace/threadsTerminalsModel.ts:37-57. */
internal fun countTerminalsByStatus(terminals: List<ThreadsTerminalSummary>): TerminalStatusCounts {
    var needsYou = 0
    var running = 0
    var exited = 0
    for (summary in terminals) {
        when (classifyTerminalStatus(summary)) {
            TerminalRosterStatus.NEEDS_YOU -> needsYou += 1
            TerminalRosterStatus.RUNNING -> running += 1
            TerminalRosterStatus.EXITED -> exited += 1
        }
    }
    return TerminalStatusCounts(
        all = terminals.size,
        needsYou = needsYou,
        running = running,
        exited = exited,
    )
}

/** RN features/workspace/threadsTerminalsModel.ts:59-67. */
internal fun filterTerminalsByStatus(
    terminals: List<ThreadsTerminalSummary>,
    filter: TerminalStatusFilter,
): List<ThreadsTerminalSummary> = when (filter) {
    TerminalStatusFilter.ALL -> terminals
    TerminalStatusFilter.NEEDS_YOU -> terminals.filter { classifyTerminalStatus(it) == TerminalRosterStatus.NEEDS_YOU }
    TerminalStatusFilter.RUNNING -> terminals.filter { classifyTerminalStatus(it) == TerminalRosterStatus.RUNNING }
    TerminalStatusFilter.EXITED -> terminals.filter { classifyTerminalStatus(it) == TerminalRosterStatus.EXITED }
}

/** RN features/workspace/threadsTerminalsModel.ts:69-89. */
internal fun terminalRowStatusBadge(summary: ThreadsTerminalSummary): TerminalRowBadge {
    val kind = classifyTerminalStatus(summary)
    return when (kind) {
        TerminalRosterStatus.NEEDS_YOU -> TerminalRowBadge(kind, "Needs you")
        TerminalRosterStatus.EXITED -> TerminalRowBadge(
            kind,
            if (summary.status == TerminalStatus.ERROR) "Error" else "Exited",
        )
        TerminalRosterStatus.RUNNING -> TerminalRowBadge(
            kind,
            if (summary.programState == "working" || summary.hasRunningSubprocess) "Running" else "Ready",
        )
    }
}

/**
 * Connected environments scoped by the active machine selection
 * (RN features/workspace/ThreadsTerminalsView.tsx:33-40).
 */
internal fun connectedMachinesForTerminals(
    machines: List<FleetMachine>,
    selectedMachineId: String?,
): List<FleetMachine> {
    val transport = selectedMachineId?.let(::machineTransportId)
    return machines.filter { machine ->
        machine.status == FleetStatus.ONLINE && (transport == null || machine.id == transport)
    }
}

/** Groups filtered terminals under their connected machines in display order (RN ThreadsTerminalsView.tsx:310-315). */
internal fun groupTerminalsByMachine(
    terminals: List<ThreadsTerminalSummary>,
    connectedMachines: List<FleetMachine>,
): List<TerminalMachineGroup> = connectedMachines.mapNotNull { machine ->
    val rows = terminals.filter { it.environmentId == machine.id }
    if (rows.isEmpty()) null else TerminalMachineGroup(machine = machine, sessions = rows)
}

/**
 * RN `basename` (features/terminal/terminalMenu.ts:32-42): Windows drive and UNC paths split on
 * `/` or `\`; POSIX paths split on `/` only because backslashes are valid POSIX filename chars.
 */
internal fun terminalBasename(input: String?): String? {
    if (input.isNullOrEmpty()) return null
    if (isWindowsAbsolutePath(input)) {
        val trimmed = input.trimEnd('/', '\\')
        if (trimmed.isEmpty()) return input
        val sep = maxOf(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
        return if (sep < 0) trimmed else trimmed.substring(sep + 1)
    }
    val normalized = input.trimEnd('/')
    if (normalized.isEmpty()) return "/"
    val slash = normalized.lastIndexOf('/')
    return if (slash < 0) normalized else normalized.substring(slash + 1)
}

/** RN features/workspace/ThreadsTerminalsView.tsx:340. */
internal fun terminalRowHeadline(
    summary: ThreadsTerminalSummary,
    threadTitles: Map<String, String>,
    fallbackTitle: String = "Thread",
): String = summary.programStateTitle?.takeIf { it.isNotBlank() }
    ?: threadTitles[summary.threadId]?.takeIf { it.isNotBlank() }
    ?: fallbackTitle

/** RN features/workspace/ThreadsTerminalsView.tsx:339-343. */
internal fun terminalRowDetail(summary: ThreadsTerminalSummary): String {
    val folder = terminalBasename(summary.cwd) ?: summary.cwd
    val message = summary.programStateMessage?.takeIf { it.isNotBlank() }
    return if (message != null) "$folder · $message" else folder
}

private fun isWindowsAbsolutePath(value: String): Boolean {
    if (value.startsWith("\\\\")) return true
    if (value.length < 2) return false
    val drive = value[0]
    val isAsciiLetter = drive in 'A'..'Z' || drive in 'a'..'z'
    if (!isAsciiLetter || value[1] != ':') return false
    return value.length == 2 || value[2] == '/' || value[2] == '\\'
}

private fun encodeUriComponent(value: String): String =
    URLEncoder.encode(value, Charsets.UTF_8.name())
        .replace("+", "%20")
        .replace("%21", "!")
        .replace("%27", "'")
        .replace("%28", "(")
        .replace("%29", ")")
        .replace("%7E", "~")

private fun decodeUriComponent(value: String): String =
    URLDecoder.decode(value.replace("+", "%2B"), Charsets.UTF_8.name())
