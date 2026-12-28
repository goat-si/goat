package si.goat.mobile.core.ffi

/** Headless JVM build stub without Rust `.so`; `AgentApprovalsCore` runs the golden-verified fallback. */
internal object DirectAgentApprovalsUniFfi {
    fun projectApprovals(@Suppress("UNUSED_PARAMETER") inputJson: String): String = ""

    fun projectHumanApprovalCard(@Suppress("UNUSED_PARAMETER") wireJson: String): String = ""
}
