import Foundation

/// Seeded turn items for the preview thread, so the feed shows a settled turn folded under "Worked for …"
/// and a running turn with subagents, a failed call and a live thought.
public extension PreviewGoatCoreFixtures {
    /// Fixed once per launch, three minutes ago, so the running turn's "Working for" reads like a live turn.
    static let feedReferenceDate = Date().addingTimeInterval(-180)

    static func sampleThreadFeed(threadID: String, messages: [ThreadMessageItem]) -> ThreadFeedSource? {
        guard threadID == "thr-ios-scaffold" else { return nil }
        let byID = Dictionary(messages.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        guard let prompt = byID["msg-1"], let summary = byID["msg-2"] else { return nil }
        func at(_ seconds: Double) -> Date { feedReferenceDate.addingTimeInterval(seconds) }
        let followUp = ThreadMessageItem(
            id: "msg-1b",
            role: .user,
            authorLabel: "You",
            body: "Run the pairing suite on the shared simulator and have two reviewers check the cutover.",
            timestampLabel: "",
            isStreaming: false,
            createdAt: at(90),
            updatedAt: at(90)
        )
        let entries: [ThreadFeedSourceEntry] = [
            .message(ThreadFeedMessage(item: prompt, runID: "run-1", createdAt: at(0))),
            .activity(ThreadFeedActivity(
                id: "r1-think", createdAt: at(2), runID: "run-1", kind: .reasoning, lifecycle: .completed,
                detail: "**Checking the suspension driver**\nThe grace timer must not outlive its generation."
            )),
            .activity(ThreadFeedActivity(
                id: "r1-read", createdAt: at(4), runID: "run-1", kind: .dynamicTool, lifecycle: .completed, action: .read,
                changedFiles: ["GoatSuspensionDriver.swift", "SuspensionContracts.swift"]
            )),
            .activity(ThreadFeedActivity(
                id: "r1-search", createdAt: at(6), runID: "run-1", kind: .fileSearch, lifecycle: .completed, action: .codeSearch,
                callText: "pattern scheduleGraceExpiration", searchQuery: "scheduleGraceExpiration"
            )),
            .activity(ThreadFeedActivity(
                id: "r1-edit", createdAt: at(9), runID: "run-1", kind: .fileChange, lifecycle: .completed, action: .edit,
                changedFiles: ["Sources/Cutover/GoatSuspensionDriver.swift"],
                lineCounts: ThreadFeedLineCounts(additions: 6, deletions: 2),
                inlineDiff: "@@ -84,4 +84,8 @@\n- let deadline = Date().addingTimeInterval(5.0)\n+ let generation = currentGeneration\n+ scheduleGraceExpiration(for: generation, seconds: 5.0)"
            )),
            .activity(ThreadFeedActivity(
                id: "r1-test", createdAt: at(12), runID: "run-1", kind: .commandExecution, lifecycle: .completed, action: .command,
                callText: "swift test --filter GoatSuspensionDriverTests", detail: "Executed 8 tests, with 0 failures", exitCode: 0
            )),
            .message(ThreadFeedMessage(
                item: summary, runID: "run-1", createdAt: at(58), updatedAt: at(64),
                checkpoint: ThreadFeedCheckpoint(runID: "run-1", fileCount: 2, additions: 9, deletions: 3),
                artifacts: [ThreadFeedArtifactRef(id: "turn-artifact-1", artifactID: nil, title: "Suspension cutover plan", pendingSourceItemID: "turn-artifact-1")]
            )),
            .item(ThreadFeedRetainedItem(id: "preview-mcp-app", createdAt: at(65), runID: "run-1",
                content: .mcpApp(attachmentID: "preview-mcp-html", title: "Preview status",
                    reference: GoatMcpAppReference(attachmentID: "preview-mcp-html", server: "Preview",
                        tool: "read_status", resourceURI: "ui://preview/status", sourceThreadID: threadID,
                        itemID: "preview-mcp-tool", runID: "run-1", itemRevision: "1")))),
            .message(ThreadFeedMessage(item: followUp, runID: "run-2", createdAt: at(90))),
            .activity(ThreadFeedActivity(
                id: "r2-boot", createdAt: at(93), runID: "run-2", kind: .commandExecution, lifecycle: .completed, action: .command,
                callText: "xcrun simctl boot \"GOAT Dev iPhone\""
            )),
            .activity(ThreadFeedActivity(
                id: "r2-pair", createdAt: at(97), runID: "run-2", kind: .commandExecution, lifecycle: .failed, action: .command,
                callText: "swift test --filter PairingAndCutoverTests",
                detail: "PairingAndCutoverTests.testQrApproval failed: expected 6-digit code", exitCode: 1, indicatesFailure: true
            )),
            .activity(ThreadFeedActivity(
                id: "r2-sub-a", createdAt: at(101), runID: "run-2", kind: .subagent, lifecycle: .inProgress, label: "Cutover reviewer",
                subagent: ThreadFeedSubagent(
                    id: "sub-a", title: "Cutover reviewer", status: .running,
                    childThreadID: "thr-keychain", providerID: "codex", modelLabel: "Codex · GPT-6.1 Terra · high",
                    startedAt: at(101)
                )
            )),
            .activity(ThreadFeedActivity(
                id: "r2-sub-b", createdAt: at(102), runID: "run-2", kind: .subagent, lifecycle: .completed, label: "Pairing reviewer",
                subagent: ThreadFeedSubagent(
                    id: "sub-b", title: "Pairing reviewer", status: .completed,
                    providerID: "claude", modelLabel: "Claude · Opus 4.6", detail: "No blocking findings.",
                    startedAt: at(102), completedAt: at(140)
                )
            )),
            .activity(ThreadFeedActivity(
                id: "r2-fix", createdAt: at(150), runID: "run-2", kind: .fileChange, lifecycle: .completed, action: .edit,
                changedFiles: ["Sources/Features/Pairing/PairingViewModel.swift"],
                lineCounts: ThreadFeedLineCounts(additions: 3, deletions: 1)
            )),
            .activity(ThreadFeedActivity(
                id: "r2-think", createdAt: at(155), runID: "run-2", kind: .reasoning, lifecycle: .inProgress,
                detail: "**Rerunning the pairing suite**\nThe code length check now reads the policy.", isStreaming: true
            )),
        ]
        // The streaming reply, when the thread has one, closes the running turn.
        let tail: [ThreadFeedSourceEntry] = byID["msg-3"].map { [.message(ThreadFeedMessage(item: $0, runID: "run-2", createdAt: at(160)))] } ?? []
        return ThreadFeedSource(
            entries: entries + tail,
            latestRun: ThreadFeedRun(runID: "run-2", status: .running, startedAt: at(90)),
            activeWorkStartedAt: at(90)
        )
    }
}

