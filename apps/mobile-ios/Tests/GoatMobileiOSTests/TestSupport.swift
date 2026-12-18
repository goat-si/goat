import Foundation
@testable import GoatMobileiOSCore

/// Release-safe test fixture implementation of `GoatCoreClientProtocol` living strictly inside `Tests/`.
final class TestGoatCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var snapshot: WorkspaceSnapshot
    private var messagesByThreadID: [String: [ThreadMessageItem]]
    private var sendGate: CheckedContinuation<Void, Never>?
    private var sendPausedWaiter: CheckedContinuation<Void, Never>?
    private var isSendPaused: Bool = false
    private var resumeRequestedEarly: Bool = false
    var pauseNextSend: Bool = false
    var forcedError: GoatCoreError?

    init(snapshot: WorkspaceSnapshot = TestGoatCoreClient.sampleSnapshot) {
        self.snapshot = snapshot
        self.messagesByThreadID = [
            "thr-ios-scaffold": [
                ThreadMessageItem(
                    id: "msg-1",
                    role: .user,
                    authorLabel: "You",
                    body: "Verify 0xdead10cc quiesce and ProMotion 120Hz feed anchor.",
                    timestampLabel: "12:41",
                    isStreaming: false
                ),
                ThreadMessageItem(
                    id: "msg-2",
                    role: .assistant,
                    authorLabel: "Build Bot",
                    body: "SQLite WAL quiesce verified across 50 background/foreground cycles with zero open handles.",
                    timestampLabel: "12:42",
                    isStreaming: false
                ),
            ],
        ]
    }

    static var sampleSnapshot: WorkspaceSnapshot {
        let primaryMachine = MachineSummary(
            id: "mac-studio",
            name: "mac-studio",
            transportLabel: "Direct LAN",
            status: .online,
            activeThreadCount: 3
        )
        let secondaryMachine = MachineSummary(
            id: "cc-linux-01",
            name: "cc-linux-01",
            transportLabel: "Pen Relay",
            status: .online,
            activeThreadCount: 1
        )
        return WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: primaryMachine,
            machines: [primaryMachine, secondaryMachine],
            bots: [
                BotRosterItem(
                    id: "bot-main",
                    name: "GOAT",
                    roleSummary: "Coordinating native iOS M2-B scaffold",
                    machineName: "mac-studio",
                    activityState: .working,
                    needsYou: true,
                    unreadCount: 1,
                    activeThreadID: "thr-ios-scaffold"
                ),
            ],
            threads: [
                ThreadSummary(
                    id: "thr-ios-scaffold",
                    title: "M2-B SwiftUI Preview App Scaffold",
                    projectName: "goat",
                    machineName: "mac-studio",
                    previewText: "SQLite WAL quiesce verified across 50 cycles.",
                    updatedRelativeLabel: "2m",
                    runState: .running,
                    unreadCount: 1,
                    isPinned: true
                ),
                ThreadSummary(
                    id: "thr-keychain",
                    title: "Keychain Cutover Contract",
                    projectName: "goat",
                    machineName: "mac-studio",
                    previewText: "Protected data gate ready for iOS 18.",
                    updatedRelativeLabel: "18m",
                    runState: .needsApproval,
                    unreadCount: 0,
                    isPinned: false
                ),
            ],
            inboxItems: [
                InboxDecisionItem(
                    id: "dec-1",
                    threadID: "thr-keychain",
                    kind: .approval,
                    title: "Approve production signing verification",
                    summary: "Confirm U9ATA49N28 Keychain access group configuration.",
                    sourceLabel: "mac-studio",
                    ageLabel: "4m",
                    requiresBiometricApproval: true
                ),
            ],
            librarySections: [
                LibrarySectionSummary(
                    id: "notes",
                    title: "Notes",
                    subtitle: "Workspace markdown notes",
                    sfSymbol: "doc.text",
                    itemCount: 12
                ),
            ]
        )
    }

    func waitUntilSendPaused() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let alreadyPaused = lock.withLock { () -> Bool in
                if isSendPaused {
                    return true
                }
                sendPausedWaiter = continuation
                return false
            }
            if alreadyPaused {
                continuation.resume()
            }
        }
    }

    func resumePausedSend() {
        let cont = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            if let current = sendGate {
                sendGate = nil
                isSendPaused = false
                return current
            }
            resumeRequestedEarly = true
            return nil
        }
        cont?.resume()
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        if let err = lock.withLock({ forcedError }) { throw err }
        return lock.withLock { snapshot }
    }

    func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        if let err = lock.withLock({ forcedError }) { throw err }
        return try lock.withLock {
            guard let target = snapshot.machines.first(where: { $0.id == id }) else {
                throw GoatCoreError.environmentOffline(environmentID: id)
            }
            snapshot = WorkspaceSnapshot(
                accountInitials: snapshot.accountInitials,
                activeMachine: target,
                machines: snapshot.machines,
                bots: snapshot.bots,
                threads: snapshot.threads,
                inboxItems: snapshot.inboxItems,
                librarySections: snapshot.librarySections
            )
            return snapshot
        }
    }

    func loadThreadDetail(threadID: String) async throws -> ThreadDetailSnapshot {
        if let err = lock.withLock({ forcedError }) { throw err }
        return try lock.withLock {
            guard let summary = snapshot.threads.first(where: { $0.id == threadID }) else {
                throw GoatCoreError.rpcFailure(message: "Thread \(threadID) not found")
            }
            return ThreadDetailSnapshot(
                summary: summary,
                messages: messagesByThreadID[threadID] ?? [],
                activeModelLabel: "Default"
            )
        }
    }

    func sendMessage(threadID: String, text: String) async throws -> ThreadMessageItem {
        let shouldPause = lock.withLock { () -> Bool in
            if pauseNextSend {
                pauseNextSend = false
                return true
            }
            return false
        }
        if shouldPause {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                let (resumeImmediately, waiter) = lock.withLock { () -> (Bool, CheckedContinuation<Void, Never>?) in
                    let w = sendPausedWaiter
                    sendPausedWaiter = nil
                    if resumeRequestedEarly {
                        resumeRequestedEarly = false
                        isSendPaused = false
                        return (true, w)
                    }
                    isSendPaused = true
                    sendGate = continuation
                    return (false, w)
                }
                waiter?.resume()
                if resumeImmediately {
                    continuation.resume()
                }
            }
        }
        if let err = lock.withLock({ forcedError }) { throw err }
        let message = ThreadMessageItem(
            id: "msg-\(UUID().uuidString.prefix(8))",
            role: .user,
            authorLabel: "You",
            body: text,
            timestampLabel: "Now",
            isStreaming: false
        )
        lock.withLock {
            messagesByThreadID[threadID, default: []].append(message)
        }
        return message
    }

    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        if let err = lock.withLock({ forcedError }) { throw err }
        lock.withLock {
            let remaining = snapshot.inboxItems.filter { $0.id != decisionID }
            snapshot = WorkspaceSnapshot(
                accountInitials: snapshot.accountInitials,
                activeMachine: snapshot.activeMachine,
                machines: snapshot.machines,
                bots: snapshot.bots,
                threads: snapshot.threads,
                inboxItems: remaining,
                librarySections: snapshot.librarySections
            )
        }
    }

    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        if let err = lock.withLock({ forcedError }) { throw err }
        return MachineSummary(
            id: "paired-1",
            name: "Paired Host",
            transportLabel: "Pen Relay",
            status: .online,
            activeThreadCount: 0
        )
    }
}
