import Foundation

/// The sample workspace of Demo Mode: a small shop team with two computers. Everything is made up and stays in memory.
/// The machine ids are the ones the preview client's other fixtures use, so every page finds its data.
enum DemoModeFixtures {
    static let studioID = "mac-studio"
    static let laptopID = "macbookpro2"
    static let machineIDs: Set<String> = [studioID, laptopID]
    static let checkoutThreadID = "thr-demo-checkout"
    static let releaseThreadID = "thr-demo-release"
    static let searchThreadID = "thr-demo-search"
    static let docsThreadID = "thr-demo-docs"
    private static let shopProjectID = PreviewGoatCoreFixtures.goatProjectID
    private static let docsProjectID = PreviewGoatCoreFixtures.penProjectID

    static func makeClient(now: Date = Date()) -> PreviewGoatCoreClient {
        let client = PreviewGoatCoreClient(snapshot: snapshot(now: now), page2Threads: [], messagesByThreadID: messages(now: now))
        client.lock.withLock { client.streamingActiveByThreadID = [:] }
        client.demoMode = DemoModeScript(library: makeLibrary(now: now), feed: { feed(threadID: $0, messages: $1, now: now) })
        fillPages(of: client)
        return client
    }

    static var machines: [MachineSummary] {
        [
            MachineSummary(id: studioID, name: "Studio Mac", transportLabel: "Sample", status: .online, activeThreadCount: 2,
                           routeKind: .directLAN, hostAddress: "sample", latencyMillis: 4),
            MachineSummary(id: laptopID, name: "Laptop", transportLabel: "Sample", status: .online, activeThreadCount: 1,
                           routeKind: .directLAN, hostAddress: "sample", latencyMillis: 9),
        ]
    }

    static var projects: [PreviewProjectRecord] {
        [
            PreviewProjectRecord(environmentID: studioID, projectID: shopProjectID, title: "corner-shop", workspaceRoot: "/Users/demo/corner-shop"),
            PreviewProjectRecord(environmentID: laptopID, projectID: docsProjectID, title: "help-center", workspaceRoot: "/Users/demo/help-center"),
        ]
    }

    static func snapshot(now: Date) -> WorkspaceSnapshot {
        WorkspaceSnapshot(
            accountInitials: "D", activeMachine: machines[0], machines: machines, bots: bots(now: now), threads: threads(now: now),
            inboxItems: inbox, librarySections: PreviewGoatCoreFixtures.sampleLibrarySections, hasMoreThreads: false, nextThreadsCursor: nil
        )
    }

    static func bots(now: Date) -> [BotRosterItem] {
        [
            BotRosterItem(id: "bot-goat", name: "GOAT Bot", roleSummary: "Plans the day and hands work to agents", machineID: studioID,
                          activityState: .idle, needsYou: false, unreadCount: 1, activeThreadID: nil, isOwnedAgent: true,
                          latestAnswerExcerpt: "The checkout fix is ready for your review."),
            BotRosterItem(id: "bot-review", name: "Reviewer", roleSummary: "Reads every change before you do", machineID: laptopID,
                          activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: nil, isOwnedAgent: true,
                          latestAnswerExcerpt: "Two small notes on the search change, nothing blocking."),
            BotRosterItem(id: "bot-scribe", name: "Scribe", roleSummary: "Writes release notes", machineID: studioID,
                          activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: nil,
                          latestAnswerExcerpt: "Release notes for version 2.4 are drafted."),
        ]
    }

    static func threads(now: Date) -> [ThreadSummary] {
        func ago(_ minutes: Double) -> Int64 { Int64((now.timeIntervalSince1970 - minutes * 60) * 1000) }
        let records = [
            PreviewThreadRecord(environmentID: studioID, threadID: checkoutThreadID, projectID: shopProjectID,
                                title: "Fix the flaky checkout test", status: .ready, pinned: true, unread: true, providerID: "codex", updatedAtMs: ago(3)),
            PreviewThreadRecord(environmentID: studioID, threadID: releaseThreadID, projectID: shopProjectID,
                                title: "Prepare release 2.4", status: .approval, unread: true, providerID: "claude", updatedAtMs: ago(18)),
            PreviewThreadRecord(environmentID: laptopID, threadID: searchThreadID, projectID: docsProjectID,
                                title: "Speed up help center search", status: .input, providerID: "claude", updatedAtMs: ago(42)),
            PreviewThreadRecord(environmentID: laptopID, threadID: docsThreadID, projectID: docsProjectID,
                                title: "Rewrite the returns guide", status: .ready, providerID: "codex", updatedAtMs: ago(1_500)),
        ]
        return records.map { $0.summary(projects: projects, machines: machines) }
    }

    static var inbox: [InboxDecisionItem] {
        [
            InboxDecisionItem(
                id: "dec-demo-tests", threadID: releaseThreadID, kind: .approval, title: "Run the release checks",
                summary: "The agent wants to run the full test suite.", requiresBiometricApproval: false, machineID: studioID,
                threadTitle: "Prepare release 2.4",
                approval: InboxApprovalRequest(detail: "npm test", reason: "Confirms version 2.4 before the release notes go out.", appName: "Terminal")
            ),
            InboxDecisionItem(
                id: "dec-demo-ship", threadID: releaseThreadID, kind: .decision, title: "Ship version 2.4 today?",
                summary: "All planned changes are in.", requiresBiometricApproval: false, machineID: studioID, threadTitle: "Prepare release 2.4",
                decision: InboxDurableDecision(
                    title: "Ship version 2.4 today?", context: "All planned changes are in and reviewed.",
                    options: [
                        InboxDecisionOption(id: "ship", label: "Ship today", consequence: "Publishes the release notes."),
                        InboxDecisionOption(id: "wait", label: "Wait until Monday"),
                    ],
                    recommendedOptionID: "ship"
                )
            ),
            InboxDecisionItem(
                id: "dec-demo-search", threadID: searchThreadID, kind: .userInput, title: "Choose the search order",
                summary: "Results can be sorted in two ways.", requiresBiometricApproval: false, machineID: laptopID,
                threadTitle: "Speed up help center search",
                questions: [
                    InboxQuestion(
                        id: "dec-demo-search", header: "Order", question: "Which results should come first?",
                        options: [
                            InboxQuestionOption(label: "Best match", description: "Closest wording first"),
                            InboxQuestionOption(label: "Newest", description: "Latest article first"),
                        ],
                        allowsCustomAnswer: true
                    ),
                ]
            ),
        ]
    }

    static var mainBot: GoatBotFullBot {
        GoatBotFullBot(id: "bot-goat", name: "GOAT Bot", machineName: "Studio Mac", machineID: studioID, isConnected: true,
                       chats: [GoatBotChat(id: "chat-main", title: "GOAT Bot")], isMain: true)
    }

    static func botChat(botID: String, chatID: String, now: Date = Date()) -> GoatBotChatSnapshot {
        func row(_ id: String, _ kind: GoatBotChatRowKind, _ text: String, _ minutes: Double) -> GoatBotChatRow {
            GoatBotChatRow(id: "\(chatID)-\(id)", kind: kind, text: text, createdAt: now.addingTimeInterval(-minutes * 60))
        }
        // A chat the person opened in the demo starts empty.
        if chatID.hasPrefix("chat-new-") { return GoatBotChatSnapshot(botID: botID, chatID: chatID, rows: []) }
        let rows: [GoatBotChatRow] = switch HostScopedThreadID.rawThreadID(from: botID) {
        case "bot-review":
            [
                row("1", .user, "Can you look over the search change?", 50),
                row("2", .bot, "Two small notes, nothing blocking:\n\n1. The new index needs a comment.\n2. One test name is misleading.", 46),
            ]
        case "bot-scribe":
            [
                row("1", .user, "Draft the release notes for version 2.4.", 40),
                row("2", .bot, "Drafted. **New:** faster search. **Fixed:** checkout no longer stalls on slow connections.", 36),
            ]
        default:
            [
                row("1", .user, "What should I look at first today?", 12),
                row("2", .bot, "Three things are waiting for you:\n\n- **Checkout fix** is ready to review\n- **Release 2.4** needs one approval\n- **Search** has a question about sorting", 11),
            ]
        }
        return GoatBotChatSnapshot(botID: botID, chatID: chatID, rows: rows)
    }

    private static func message(
        _ id: String, _ role: ThreadMessageRole, _ body: String, at date: Date, diff: ThreadDiffPreview? = nil, ask: ThreadAskRequestCard? = nil,
        approval: ThreadInlineApprovalCard? = nil
    ) -> ThreadMessageItem {
        ThreadMessageItem(
            id: id, role: role, authorLabel: role == .user ? "You" : "GOAT", body: body, timestampLabel: "", isStreaming: false,
            createdAt: date, updatedAt: date, diffPreview: diff, inlineApproval: approval, askRequest: ask
        )
    }

    static func messages(now: Date) -> [String: [ThreadMessageItem]] {
        func ago(_ minutes: Double) -> Date { now.addingTimeInterval(-minutes * 60) }
        return [
            checkoutThreadID: [
                message("demo-c1", .user, "The checkout test fails about once in ten runs. Can you find out why and fix it?", at: ago(9)),
                message("demo-c2", .assistant, """
                ## The test is stable now

                The test clicked **Pay** before the sample payment service was ready.

                - Waits for the service before the first click
                - Passed 50 of 50 runs

                ```ts
                await payments.ready();
                await page.getByRole("button", { name: "Pay" }).click();
                ```
                """, at: ago(3)),
            ],
            releaseThreadID: [
                message("demo-r1", .user, "Get version 2.4 ready and tell me when you need me.", at: ago(25)),
                message("demo-r2", .assistant, "The notes are drafted. I would like to run the full test suite before you publish them.", at: ago(18),
                        approval: ThreadInlineApprovalCard(decisionID: "dec-demo-tests", title: "Run the release checks", summary: "npm test",
                                                           requiresBiometricApproval: false)),
            ],
            searchThreadID: [
                message("demo-s1", .user, "Search in the help center feels slow. Make it faster.", at: ago(60)),
                message("demo-s2", .assistant, "Search now answers in about 80 ms instead of 600 ms. One question before I finish.", at: ago(42),
                        ask: ThreadAskRequestCard(decisionID: "dec-demo-search", question: "Which results should come first?",
                                                  options: ["Best match", "Newest"], allowCustomAnswer: true)),
            ],
            docsThreadID: [
                message("demo-d1", .user, "Rewrite the returns guide in plain language.", at: ago(1_520)),
                message("demo-d2", .assistant, "Done. The guide is half as long and starts with the three steps most people need.", at: ago(1_500)),
            ],
        ]
    }

    /// The checkout thread with its work log. Messages sent in the demo follow the ones that were there.
    static func feed(threadID: String, messages: [ThreadMessageItem], now: Date) -> ThreadFeedSource? {
        guard threadID == checkoutThreadID, let prompt = messages.first(where: { $0.id == "demo-c1" }),
              let answer = messages.first(where: { $0.id == "demo-c2" }) else { return nil }
        let start = now.addingTimeInterval(-9 * 60)
        func at(_ seconds: Double) -> Date { start.addingTimeInterval(seconds) }
        let run = "demo-run-1"
        let work: [ThreadFeedSourceEntry] = [
            .message(ThreadFeedMessage(item: prompt, runID: run, createdAt: at(0))),
            .activity(ThreadFeedActivity(id: "demo-a1", createdAt: at(4), runID: run, kind: .dynamicTool, lifecycle: .completed, action: .read,
                                         changedFiles: ["checkout.spec.ts", "payments.ts"])),
            .activity(ThreadFeedActivity(id: "demo-a2", createdAt: at(40), runID: run, kind: .commandExecution, lifecycle: .completed, action: .command,
                                         callText: "npm test -- checkout", detail: "1 of 10 runs failed", exitCode: 1)),
            .activity(ThreadFeedActivity(id: "demo-a3", createdAt: at(150), runID: run, kind: .fileChange, lifecycle: .completed, action: .edit,
                                         changedFiles: ["tests/checkout.spec.ts"], lineCounts: ThreadFeedLineCounts(additions: 2, deletions: 1),
                                         inlineDiff: "@@ -12,3 +12,4 @@\n- await page.click(\"#pay\")\n+ await payments.ready()\n+ await page.getByRole(\"button\", { name: \"Pay\" }).click()")),
            .activity(ThreadFeedActivity(id: "demo-a4", createdAt: at(330), runID: run, kind: .commandExecution, lifecycle: .completed, action: .command,
                                         callText: "npm test -- checkout --repeat 50", detail: "50 passed", exitCode: 0)),
            .message(ThreadFeedMessage(item: answer, runID: run, createdAt: at(360), updatedAt: at(360),
                                       checkpoint: ThreadFeedCheckpoint(runID: run, fileCount: 1, additions: 2, deletions: 1))),
        ]
        let sent = messages.filter { $0.id != prompt.id && $0.id != answer.id }.map {
            ThreadFeedSourceEntry.message(ThreadFeedMessage(item: $0, runID: "demo-run-2", createdAt: $0.createdAt ?? now))
        }
        return ThreadFeedSource(entries: work + sent, latestRun: ThreadFeedRun(runID: run, status: .completed, startedAt: at(0)), activeWorkStartedAt: nil)
    }
}

/// What the preview client does differently in Demo Mode: its own feed, and a finished sample reply to each message.
struct DemoModeScript: Sendable {
    let library: PreviewLibraryClient
    let feed: @Sendable (_ threadID: String, _ messages: [ThreadMessageItem]) -> ThreadFeedSource?

    func reply(after message: ThreadMessageItem) -> ThreadMessageItem {
        let at = (message.createdAt ?? Date()).addingTimeInterval(1)
        return ThreadMessageItem(
            id: "demo-reply-\(message.id)", role: .assistant, authorLabel: "GOAT", body: DemoModeText.sampleReply.string(), timestampLabel: "",
            isStreaming: false, createdAt: at, updatedAt: at
        )
    }
}
