package si.goat.mobile.features.library.projects

import si.goat.mobile.core.ffi.DirectSharedRuleUniFfi
import si.goat.mobile.core.ffi.RustApprovalScan

sealed interface ApproveQrPayload {
    val expSec: Long

    data class MeshJoin(
        val joinChallenge: String,
        val pubKeyHash: String,
        val meshId: String,
        val approverNodeId: String,
        val requestId: String,
        override val expSec: Long,
    ) : ApproveQrPayload

    data class TempWeb(
        val session: String,
        val nonce: String,
        val pubKeyHash: String,
        val origin: String,
        override val expSec: Long,
    ) : ApproveQrPayload
}

sealed interface ApproveQrClassification {
    data class Valid(val payload: ApproveQrPayload) : ApproveQrClassification
    data class Expired(val reason: String) : ApproveQrClassification
    data class Invalid(val reason: String) : ApproveQrClassification
}

/** Reads approval codes of the in-app scanner. The rule is links/approval_qr.rs. */
object ApproveQrParser {
    const val WEB_PATH = "web/v1"
    private const val BYTE_ORDER_MARK = '\uFEFF'

    /** [nowSec] is in seconds. A string that is no approval code returns null. */
    fun classify(raw: String, nowSec: Long): ApproveQrClassification? {
        // The core drops U+FEFF around a code, as JavaScript does. This app never did, and a pairing link may follow one.
        val trimmed = raw.trim()
        if (trimmed.startsWith(BYTE_ORDER_MARK)) return null
        val refusal = when {
            trimmed.endsWith(BYTE_ORDER_MARK) -> "QR URI must not contain whitespace or control characters"
            nowSec < 0L -> "nowMs must be a non-negative finite number"
            else -> null
        }
        if (refusal != null) return if (isBlockedExternalApprovalDeepLink(raw)) ApproveQrClassification.Invalid(refusal) else null
        return when (val scan = DirectSharedRuleUniFfi.approvalScan(raw, nowSec.coerceAtMost(Long.MAX_VALUE / 1000L) * 1000L)) {
            is RustApprovalScan.MeshJoin -> ApproveQrClassification.Valid(
                ApproveQrPayload.MeshJoin(
                    scan.joinChallenge, scan.pubKeyHash, scan.meshId, scan.approverNodeId, scan.requestId, scan.expSec,
                ),
            )
            is RustApprovalScan.TempWeb -> ApproveQrClassification.Valid(
                ApproveQrPayload.TempWeb(scan.session, scan.nonce, scan.pubKeyHash, scan.origin, scan.expSec),
            )
            is RustApprovalScan.Expired -> ApproveQrClassification.Expired(scan.reason)
            is RustApprovalScan.Invalid -> ApproveQrClassification.Invalid(scan.reason)
            RustApprovalScan.NotApproval -> null
        }
    }

    fun validateTempWebOrigin(origin: String, allowLoopbackForTests: Boolean = false): Boolean =
        DirectSharedRuleUniFfi.webOriginRefusal(origin, allowLoopbackForTests) == null

    fun isBlockedExternalApprovalDeepLink(url: String): Boolean = DirectSharedRuleUniFfi.isBlockedApprovalLink(url)
}
