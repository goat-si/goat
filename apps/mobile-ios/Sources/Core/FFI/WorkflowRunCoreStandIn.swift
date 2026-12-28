#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// The names of `workflows_ffi.rs` where the Rust core is not linked, which is only `swift test` on a Mac. The app never
// compiles this part. It projects nothing: every rule about phases, order and limits stays in the core, and the Mac tests
// build the records they draw.

enum FfiWorkflowRunStatus: Sendable, Equatable, Hashable { case queued, running, completed, failed, interrupted, cancelled, unknown }
enum FfiWorkflowAgentState: Sendable, Equatable, Hashable { case queued, running, completed, failed, stopped, unknown }
enum FfiWorkflowPhaseState: Sendable, Equatable, Hashable { case waiting, running, completed, failed }

struct FfiWorkflowAgentCounts: Sendable, Equatable, Hashable { var total, queued, running, completed, failed: UInt32 }

struct FfiWorkflowPhase: Sendable, Equatable, Hashable {
    var index, position, count: UInt32
    var title: String
    var detail: String?
    var state: FfiWorkflowPhaseState
    var done, failed, running, queued, total: UInt32
}

struct FfiWorkflowAgent: Sendable, Equatable, Hashable {
    var index: UInt32
    var label: String
    var state: FfiWorkflowAgentState
    var agentId: String?
    var phaseIndex: UInt32?
    var model, error, lastToolName, lastToolSummary: String?
    var tokens: UInt64?
    var toolCalls: UInt32?
    var durationMs: UInt64?
}

struct FfiWorkflowFailure: Sendable, Equatable, Hashable { var index: UInt32, label: String, message: String? }
struct FfiNativeStopTarget: Sendable, Equatable, Hashable { var targetJson, subagentId, expectedRunId: String }

struct FfiWorkflowRunView: Sendable, Equatable, Hashable {
    var taskId: String
    var runId, name: String?
    var status: FfiWorkflowRunStatus
    var isActive: Bool
    var currentPhase: FfiWorkflowPhase?
    var phases: [FfiWorkflowPhase]
    var counts: FfiWorkflowAgentCounts
    var autoOpen: Bool
    var visibleAgents, moreAgents: [FfiWorkflowAgent]
    var hiddenCount, failureCount: UInt32
    var inlineFailures: [FfiWorkflowFailure]
    var stopTarget: FfiNativeStopTarget?
    var canResume: Bool
    var resumableRunId, usageLimitResetsAt, interruptionReason: String?
    var totalTokens: UInt64?
    var toolCalls: UInt32?
    var durationMs: UInt64?
    var lastToolName, lastToolSummary: String?
}

struct FfiLiveWork: Sendable, Equatable, Hashable {
    var taskId: String
    var isWorkflow, isPending: Bool
    var itemId, parentTaskId, title, progress, lastToolName, lastToolSummary: String?
    var tokens: UInt64?
    var toolCalls: UInt32?
    var durationMs: UInt64?
    var startedAt: String
    var stopTarget: FfiNativeStopTarget?
    var workflow: FfiWorkflowRunView?
}

func workflowItemViewJson(itemJson: String) -> FfiWorkflowRunView? { nil }

final class LiveWorkHandle: Sendable {
    func subscribed(subId: String) {}
    func disconnected() {}
    func applyFrameJson(frameJson: String) -> Bool { false }
    func items() -> [FfiLiveWork] { [] }
    func hiddenCount() -> UInt32 { 0 }
}
#endif
