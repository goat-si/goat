package si.goat.mobile.core.ffi

/** The seam of `workflows_ffi.rs` on a JVM without the Rust library. An app never contains it, and it projects nothing. */
internal object DirectWorkflowRunUniFfi : WorkflowRunFfi {
    override fun itemView(itemJson: String): RustWorkflowRun? = null

    override fun liveWork(): RustLiveWorkReader = object : RustLiveWorkReader {
        override fun subscribed(subId: String) = Unit
        override fun applyFrameJson(frameJson: String): Boolean = false
        override fun items(): List<RustLiveWork> = emptyList()
        override fun hiddenCount(): Int = 0
    }
}
