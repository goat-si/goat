package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiApprovalQrScan
import expo.modules.goatpenrs.core.FfiApprovalQrTarget
import expo.modules.goatpenrs.core.FfiWeightedSearchField
import expo.modules.goatpenrs.core.approvalTempWebOriginRefusal as nativeApprovalTempWebOriginRefusal
import expo.modules.goatpenrs.core.classifyApprovalQrPayload as nativeClassifyApprovalQrPayload
import expo.modules.goatpenrs.core.composerScoreTriggerFields as nativeComposerScoreTriggerFields
import expo.modules.goatpenrs.core.isBlockedApprovalDeepLink as nativeIsBlockedApprovalDeepLink
import java.nio.charset.CharacterCodingException

/**
 * The shared rules through the generated bindings. Without the library an approval is refused and no row matches. The same goes for
 * text that is not valid Unicode, such as half an emoji: the bindings throw on it before they reach the library.
 */
internal object DirectSharedRuleUniFfi : SharedRuleFfi {
    private const val REFUSED = "The approval code cannot be checked on this phone"

    private inline fun <T> checked(refused: T, call: () -> T): T =
        try {
            call()
        } catch (_: LinkageError) {
            refused
        } catch (_: CharacterCodingException) {
            refused
        }

    override fun composerScore(query: String, primary: String, aliases: List<String>, secondary: List<Pair<String, Double>>): Double? =
        checked(null) {
            nativeComposerScoreTriggerFields(query, primary, aliases, secondary.map { FfiWeightedSearchField(it.first, it.second) })
        }

    override fun approvalScan(raw: String, nowMs: Long): RustApprovalScan =
        checked(RustApprovalScan.Invalid(REFUSED)) { scan(nativeClassifyApprovalQrPayload(raw, nowMs.coerceAtLeast(0L).toULong())) }

    override fun isBlockedApprovalLink(raw: String): Boolean = checked(true) { nativeIsBlockedApprovalDeepLink(raw) }

    override fun webOriginRefusal(origin: String, allowLoopback: Boolean): String? =
        checked(REFUSED) { nativeApprovalTempWebOriginRefusal(origin, allowLoopback) }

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
