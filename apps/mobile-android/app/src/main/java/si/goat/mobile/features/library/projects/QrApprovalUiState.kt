package si.goat.mobile.features.library.projects

/** Paired computer that must confirm this phone's approval key. apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:307-322. */
fun qrBindHost(state: QrApprovalUiState): QrHostOption? {
    val web = state.web
    if (web != null) {
        return web.computers.firstOrNull { it.environmentId == state.selectedHostId }
            ?: web.computers.singleOrNull()
    }
    val mesh = state.payload as? ApproveQrPayload.MeshJoin ?: return null
    if (state.mesh == null) return null
    return QrHostOption(environmentId = mesh.approverNodeId, label = mesh.approverNodeId, nodeId = mesh.approverNodeId)
}

enum class QrApprovalPhase { IDLE, LOADING, REVIEW, SIGNING, SUCCESS, FAILED }

data class QrApprovalUiState(
    val phase: QrApprovalPhase = QrApprovalPhase.IDLE,
    val payload: ApproveQrPayload? = null,
    val mesh: MeshInspect? = null,
    val web: WebInspect? = null,
    val code: String = "",
    val error: String? = null,
    val nowMs: Long = 0,
    val selectedHostId: String? = null,
    val needsSignKeyBind: Boolean = false,
    val bindingKey: Boolean = false,
    val bindPendingOnDesktop: Boolean = false,
) {
    /** apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:324-334,484-491,580,615. */
    val remainingMs: Long
        get() = (mesh?.expiresAtMs ?: web?.expiresAtMs)?.let { (it - nowMs).coerceAtLeast(0L) } ?: 0L
    val expiresLabel: String
        get() = if (remainingMs == 0L) "Expired" else "${(remainingMs + 999L) / 1000L}s"
    val approveEnabled: Boolean
        get() {
            if (phase != QrApprovalPhase.REVIEW || remainingMs == 0L) return false
            return when (payload) {
                is ApproveQrPayload.MeshJoin -> mesh != null && QrVerification.normalizeMeshCode(code) != null
                is ApproveQrPayload.TempWeb -> web != null && web.computers.any { it.environmentId == selectedHostId } &&
                    QrVerification.isValidWebMatch(code)
                null -> false
            }
        }
}
