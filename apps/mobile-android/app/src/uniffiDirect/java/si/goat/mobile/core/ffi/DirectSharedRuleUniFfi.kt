package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiApprovalQrScan
import expo.modules.goatpenrs.core.FfiApprovalQrTarget
import expo.modules.goatpenrs.core.FfiWeightedSearchField
import expo.modules.goatpenrs.core.approvalTempWebOriginRefusal as nativeApprovalTempWebOriginRefusal
import expo.modules.goatpenrs.core.classifyApprovalQrPayload as nativeClassifyApprovalQrPayload
import expo.modules.goatpenrs.core.composerScoreTriggerFields as nativeComposerScoreTriggerFields
import expo.modules.goatpenrs.core.isBlockedApprovalDeepLink as nativeIsBlockedApprovalDeepLink

/** The shared rules through the generated bindings. Without the library an approval is refused and no row matches. */
internal object DirectSharedRuleUniFfi : SharedRuleFfi {
    private const val NO_LIBRARY = "The approval code cannot be checked on this phone"

    override fun composerScore(query: String, primary: String, aliases: List<String>, secondary: List<Pair<String, Double>>): Double? =
        try {
            nativeComposerScoreTriggerFields(query, primary, aliases, secondary.map { FfiWeightedSearchField(it.first, it.second) })
        } catch (_: LinkageError) {
            null
        }

    override fun approvalScan(raw: String, nowMs: Long): RustApprovalScan =
        try {
            scan(nativeClassifyApprovalQrPayload(raw, nowMs.coerceAtLeast(0L).toULong()))
        } catch (_: LinkageError) {
            RustApprovalScan.Invalid(NO_LIBRARY)
        }

    override fun isBlockedApprovalLink(raw: String): Boolean =
        try { nativeIsBlockedApprovalDeepLink(raw) } catch (_: LinkageError) { true }

    override fun webOriginRefusal(origin: String, allowLoopback: Boolean): String? =
        try { nativeApprovalTempWebOriginRefusal(origin, allowLoopback) } catch (_: LinkageError) { NO_LIBRARY }

    private fun scan(native: FfiApprovalQrScan): RustApprovalScan = when (native) {
        is FfiApprovalQrScan.MeshJoin -> native.payload.let {
            RustApprovalScan.MeshJoin(
                it.joinChallenge, it.newDevicePubKeyHash, it.targetMeshId, it.approverNodeId, it.requestId, it.expSec.toLong(),
            )
        }
        is FfiApprovalQrScan.TempWeb -> native.payload.let {
            RustApprovalScan.TempWeb(it.qrSessionId, it.nonce, it.webPubKeyHash, it.origin, it.expSec.toLong())
        }
        is FfiApprovalQrScan.Expired ->
            RustApprovalScan.Expired(native.target == FfiApprovalQrTarget.MESH_JOIN, native.expSec.toLong(), native.reason)
        is FfiApprovalQrScan.Invalid -> RustApprovalScan.Invalid(native.reason)
        FfiApprovalQrScan.NotApprovalQr -> RustApprovalScan.NotApproval
    }
}
