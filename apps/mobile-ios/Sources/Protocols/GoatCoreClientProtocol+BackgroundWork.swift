import Foundation

/// RN threadExecution.ts:754–765, 792–822; the producer supplies the presented labels and collected PR watches.
public struct ThreadBackgroundWork: Sendable, Equatable {
    public struct Item: Sendable, Equatable, Identifiable {
        public enum Kind: String, Sendable, Equatable { case subagent, command, monitor, backgroundTask = "background_task" }
        public var taskID: String
        public var kind: Kind
        public var label: String
        public var description: String?
        public var childThreadID: String?
        public var waiting: Bool
        public var id: String { taskID }

        public init(taskID: String, kind: Kind, label: String, description: String?, childThreadID: String?, waiting: Bool) {
            self.taskID = taskID; self.kind = kind; self.label = label; self.description = description
            self.childThreadID = childThreadID; self.waiting = waiting
        }
    }
    public var items: [Item]
    public var parentBusy: Bool
    /// RN `canOperateThread`: this connection may stop the thread's work (ThreadDetailScreen.tsx:676-680).
    public var canOperateThread: Bool
    /// RN `delegateChildStopToParent`: the host stops the children with the parent (its `threadStop` capability on a
    /// thread of this machine), so one stop goes to the parent alone (ThreadDetailScreen.tsx:698-706).
    public var delegatesChildStopToParent: Bool
    public init(items: [Item], parentBusy: Bool, canOperateThread: Bool, delegatesChildStopToParent: Bool = false) {
        self.items = items; self.parentBusy = parentBusy; self.canOperateThread = canOperateThread
        self.delegatesChildStopToParent = delegatesChildStopToParent
    }
}

public extension GoatCoreClientProtocol {
    /// RN `interruptThreadTurn({ environmentId, input: { threadId } })` (floating-working-status.ts:333-370): the stop
    /// names the machine that reported the work, so a thread id on another machine is never stopped by mistake.
    func interruptThreadTurn(environmentID: String, threadID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "interruptThreadTurn")
    }

    func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> {
        AsyncThrowingStream { $0.finish(throwing: GoatCoreError.coreBindingNotAttached(operation: "subscribeThreadBackgroundWork")) }
    }
}
