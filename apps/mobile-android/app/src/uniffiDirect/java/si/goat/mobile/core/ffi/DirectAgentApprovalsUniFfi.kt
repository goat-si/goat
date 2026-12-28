package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.projectAgentApprovalsJson as nativeProjectAgentApprovalsJson
import expo.modules.goatpenrs.core.projectHumanApprovalCardJson as nativeProjectHumanApprovalCardJson

/** Agent approvals & `human_approval/1` rules from the shared Rust core (`goat2-client-core`). */
internal object DirectAgentApprovalsUniFfi {
    fun projectApprovals(inputJson: String): String = nativeProjectAgentApprovalsJson(inputJson)

    fun projectHumanApprovalCard(wireJson: String): String = nativeProjectHumanApprovalCardJson(wireJson)
}
