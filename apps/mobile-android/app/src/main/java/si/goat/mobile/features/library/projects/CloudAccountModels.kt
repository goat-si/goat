package si.goat.mobile.features.library.projects

enum class CloudAccountStatus { SIGNED_OUT, SIGNING_IN, AWAITING_APPROVAL, SIGNED_IN }

enum class CloudRoomState { CONNECTED, CONNECTING, PAUSED, IDLE }

enum class BrowserFlowState { WAITING, PAUSED }

data class CloudMachine(
    val nodeId: String,
    val name: String,
    val online: Boolean,
    val revoked: Boolean = false,
)

data class CloudAccount(
    val accountId: String,
    val email: String?,
    val machines: List<CloudMachine>,
)

data class PendingMachineApproval(
    val nodeId: String,
    val machineName: String,
    val code: String,
)

data class CloudAccountSnapshot(
    val status: CloudAccountStatus = CloudAccountStatus.SIGNED_OUT,
    val account: CloudAccount? = null,
    val roomState: CloudRoomState = CloudRoomState.IDLE,
    val pendingApproval: PendingMachineApproval? = null,
    val error: String? = null,
    val browserFlow: BrowserFlowState? = null,
    val busyMachineId: String? = null,
)

/**
 * GOAT Account card copy. apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:49-52,570-770.
 * The ellipsis characters are U+2026, matching the React Native strings.
 */
object CloudAccountFormat {
    const val EMPTY_MACHINES =
        "No online machines found on this account yet. Sign into GOAT Desktop with the same account or scan a QR code below."
    const val SIGN_IN_HELPER =
        "Opens a secure browser sign-in and returns you to GOAT when it finishes. New phones require 1-click approval on Desktop. QR pairing below always works without an account."
    const val APPROVAL_INSTRUCTIONS = "Match this 6-digit code on your computer and click Approve."
    const val BROWSER_PAUSED_BODY =
        "You came back to GOAT before sign-in finished. Continue where you left off, or cancel."

    fun roomLabel(state: CloudRoomState): String = when (state) {
        CloudRoomState.CONNECTED -> "Live"
        CloudRoomState.CONNECTING -> "Connecting"
        CloudRoomState.PAUSED -> "Paused"
        CloudRoomState.IDLE -> "Pen 2 E2EE"
    }

    fun title(snapshot: CloudAccountSnapshot): String =
        if (snapshot.account != null) "GOAT Account" else "Connect with Google"

    fun subtitle(snapshot: CloudAccountSnapshot): String {
        val account = snapshot.account ?: return "Find your signed-in machines automatically"
        val email = account.email
        return if (email.isNullOrBlank()) account.accountId else email
    }

    fun machineStatus(machine: CloudMachine): String = when {
        machine.revoked -> "Removed from machine"
        machine.online -> "Online on your account"
        else -> "Offline"
    }

    fun formatSasCode(code: String): String {
        val compact = code.filterNot { it.isWhitespace() }
        return if (compact.length == 6) compact.substring(0, 3) + " " + compact.substring(3) else code
    }

    fun approvalTitle(machineName: String): String = "Approve on " + machineName

    fun googleButtonLabel(signingIn: Boolean): String = if (signingIn) "Opening browser\u2026" else "Continue with Google"

    fun browserFlowTitle(state: BrowserFlowState): String = when (state) {
        BrowserFlowState.WAITING -> "Finish sign-in in your browser"
        BrowserFlowState.PAUSED -> "Sign-in isn't finished"
    }

    fun machineButtonLabel(busy: Boolean): String = if (busy) "Requesting\u2026" else "Connect"
}

/** apps/mobile/src/features/cloud/mobileCloudSession.ts:943-954 preserves registration retries. */
internal fun CloudAccountSnapshot.endAccountFlow(error: Throwable? = null): CloudAccountSnapshot = copy(
    status = when {
        status == CloudAccountStatus.AWAITING_APPROVAL && pendingApproval != null -> CloudAccountStatus.AWAITING_APPROVAL
        account != null -> CloudAccountStatus.SIGNED_IN
        else -> CloudAccountStatus.SIGNED_OUT
    },
    browserFlow = null,
    busyMachineId = null,
    error = error?.let(::sanitizeAccountError),
)

/** apps/mobile/src/features/cloud/mobileOAuth.ts:125-142,380-385 and
 * apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:398-406.
 */
internal fun sanitizeAccountError(error: Throwable): String {
    val message = error.message.orEmpty()
    if (error is android.content.ActivityNotFoundException || message == "ERR_NO_MATCHING_ACTIVITY" ||
        message.contains("no matching browser activity found", ignoreCase = true)
    ) {
        return "No browser can open sign-in. Turn on or install a browser such as Chrome, then try again."
    }
    val names = "device_code|deviceCode|code_verifier|assertion|room_key|roomKey|token|entitlement|proof|noiseKey"
    val cleaned = message
        .replace(Regex("""eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]*"""), "[redacted-jwt]")
        .replace(Regex("""(?i)Bearer\s+[A-Za-z0-9._~+/-]+=*"""), "Bearer [redacted]")
        .replace(Regex("""(?i)"(?:$names)"\s*:\s*"[^"]*""""), "\"[redacted]\"")
        .replace(Regex("""(?i)(?:$names)=[^\s&"']+"""), "[redacted]")
        .trim()
        .ifEmpty { "Sign-in could not be completed." }
    return if (cleaned.length > 220) cleaned.take(217) + "..." else cleaned
}
