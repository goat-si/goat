package si.goat.mobile.core.ffi

/** Stands in for the shared rules on a JVM without the Rust library. An app never contains it. SharedRuleVectorsTest holds it to the core. */
internal object DirectSharedRuleUniFfi : SharedRuleFfi {
    override fun composerScore(query: String, primary: String, aliases: List<String>, secondary: List<Pair<String, Double>>): Double? =
        ComposerScoringStandIn.scoreFields(query, primary, aliases, secondary)

    override fun approvalScan(raw: String, nowMs: Long): RustApprovalScan = ApprovalQrStandIn.scan(raw, nowMs / 1000L)

    override fun isBlockedApprovalLink(raw: String): Boolean = ApprovalQrStandIn.isBlockedLink(raw)

    override fun webOriginRefusal(origin: String, allowLoopback: Boolean): String? = ApprovalQrStandIn.originRefusal(origin, allowLoopback)
}
