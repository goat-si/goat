import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Rewinding, switching and previewing a restore on a thread that another machine owns (#7061). The connected host
/// forwards these frames only when its `host_status` says `remoteConversationBranching`.
enum MobileWireRemoteBranching {
    /// What a phone may send to another machine. `checkpoint_restore` is a preview only.
    static let phoneMethods: Set<String> = ["rewind_branch", "switch_branch", "checkpoint_restore"]
    /// Every frame behind the host's flag. Undoing a restore stays on the computer itself.
    static let gatedMethods: Set<String> = phoneMethods.union(["checkpoint_redo"])

    static func isOpen(_ method: String, gateFlags: MobileWireRemoteCommandGateFlags?) -> Bool {
        coreRoutesBranching && gateFlags?.remoteConversationBranching == true && phoneMethods.contains(method)
    }

    /// The host's phone policy (`contract_verify`): a restore on its own must be a dry run, and a rewind that puts files
    /// back must name the plan the person saw.
    static func allowsPhoneParams(_ method: String, params: [String: Any]?) -> Bool {
        guard let params else { return false }
        func isSet(_ key: String) -> Bool { params[key].map { !($0 is NSNull) } ?? false }
        switch method {
        case "checkpoint_restore": return MobileWireRoutingBridge.exactJSONBool(params["dryRun"]) == true
        case "rewind_branch": return !isSet("restoreCheckpointTurn") || isSet("expectedPlanHash")
        case "switch_branch": return true
        default: return false
        }
    }

    #if canImport(GoatClientCore)
    /// A core built before #7061 has no such flag and refuses the frames, so nothing may offer them either.
    static let coreRoutesBranching = GoatClientCore.allSupportedRemoteCommandGateFlags().branchingFlag
    #else
    static let coreRoutesBranching = true

    static func outdatedHostBlock(machineLabel: String) -> MobileWireRemoteCommandBlock {
        MobileWireRemoteCommandBlock(
            category: "branching", code: "failed_precondition", reason: "remote_outdated",
            detailMessage: "Update GOAT 2 on the connected host to edit earlier messages and switch versions on \(machineLabel).",
            retryable: false
        )
    }
    #endif
}

#if canImport(GoatClientCore)
/// The generated struct has `remoteConversationBranching` from #7061 on. With an older core this default answers, so the
/// same source builds against both.
protocol RemoteBranchingGateField {
    var remoteConversationBranching: Bool { get }
}

extension RemoteBranchingGateField {
    var remoteConversationBranching: Bool { false }
}

extension FfiRemoteCommandGateFlags: RemoteBranchingGateField {
    var branchingFlag: Bool { remoteConversationBranching }

    /// The core's closed flags, with the branching flag set when asked. An older core ignores the key.
    static func closed(branching: Bool) -> FfiRemoteCommandGateFlags {
        let status = #"{"type":"host_status","remoteConversationBranching":true}"#
        guard branching, let parsed = try? GoatClientCore.wireParseRemoteGateFlagsJson(hostStatusJson: status) else {
            return GoatClientCore.defaultRemoteCommandGateFlags()
        }
        return parsed
    }
}
#endif
