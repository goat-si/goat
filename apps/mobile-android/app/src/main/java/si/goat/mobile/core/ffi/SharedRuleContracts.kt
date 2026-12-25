package si.goat.mobile.core.ffi

/**
 * Kotlin side of composer_scoring.rs and links/approval_qr.rs, rules that both native apps take from the core.
 * Implemented by DirectSharedRuleUniFfi in src/uniffiDirect (the Rust library) and src/uniffiStub (a JVM without it).
 */
interface SharedRuleFfi {
    /** How well a menu row matches, 0 to 1, or null when it does not. [secondary] holds further texts with their weight. */
    fun composerScore(query: String, primary: String, aliases: List<String>, secondary: List<Pair<String, Double>>): Double?

    /** What the in-app scanner reads in [raw]. */
    fun approvalScan(raw: String, nowMs: Long): RustApprovalScan

    /** Whether a link from outside the app asks for an approval, which the app refuses. */
    fun isBlockedApprovalLink(raw: String): Boolean

    /** Why a temporary login may not name this web origin, or null when it may. */
    fun webOriginRefusal(origin: String, allowLoopback: Boolean): String?
}

sealed interface RustApprovalScan {
    data class MeshJoin(
        val joinChallenge: String,
        val pubKeyHash: String,
        val meshId: String,
        val approverNodeId: String,
        val requestId: String,
        val expSec: Long,
    ) : RustApprovalScan

    data class TempWeb(val session: String, val nonce: String, val pubKeyHash: String, val origin: String, val expSec: Long) : RustApprovalScan

    data class Expired(val isMeshJoin: Boolean, val expSec: Long, val reason: String) : RustApprovalScan

    data class Invalid(val reason: String) : RustApprovalScan

    data object NotApproval : RustApprovalScan
}
