import Foundation

/// Deterministic seed data for `PreviewGoatCoreClient` (strictly for tests & explicit Preview/Demo mode).
public enum PreviewGoatCoreFixtures {
    public static var sampleModels: [ComposerModelOption] {
        [
            ComposerModelOption(id: "claude-opus-4-6", displayName: "Claude Opus 4.6", providerLabel: "Anthropic"),
            ComposerModelOption(id: "gpt-6-3-astra", displayName: "GPT-6.3 Astra", providerLabel: "OpenAI"),
            ComposerModelOption(id: "gemini-4-neon", displayName: "Gemini 4 Neon", providerLabel: "Google"),
        ]
    }

    public static var sampleAutocompleteItems: [ComposerAutocompleteItem] {
        [
            ComposerAutocompleteItem(
                id: "m-goat",
                trigger: .mention,
                insertText: "@goat ",
                title: "@goat",
                subtitle: "Primary workspace coordinator",
                sfSymbol: "cpu"
            ),
            ComposerAutocompleteItem(
                id: "m-reviewer",
                trigger: .mention,
                insertText: "@reviewer ",
                title: "@reviewer",
                subtitle: "Read-only code and security auditor",
                sfSymbol: "checkmark.shield"
            ),
            ComposerAutocompleteItem(
                id: "m-file",
                trigger: .mention,
                insertText: "@GoatTokens.swift ",
                title: "@GoatTokens.swift",
                subtitle: "Design system color & layout tokens",
                sfSymbol: "doc.text"
            ),
            ComposerAutocompleteItem(
                id: "s-plan",
                trigger: .slash,
                insertText: "/plan ",
                title: "/plan",
                subtitle: "Draft a step-by-step change plan first",
                sfSymbol: "list.bullet.clipboard"
            ),
            ComposerAutocompleteItem(
                id: "s-review",
                trigger: .slash,
                insertText: "/review ",
                title: "/review",
                subtitle: "Audit uncommitted diff on current branch",
                sfSymbol: "magnifyingglass"
            ),
            ComposerAutocompleteItem(
                id: "s-compact",
                trigger: .slash,
                insertText: "/compact",
                title: "/compact",
                subtitle: "Summarize context window for this thread",
                sfSymbol: "arrow.down.right.and.arrow.up.left"
            ),
        ]
    }

    public static var sampleSnapshot: WorkspaceSnapshot {
        let primaryMachine = MachineSummary(
            id: "mac-studio",
            name: "mac-studio",
            transportLabel: "Direct LAN",
            status: .online,
            activeThreadCount: 3,
            routeKind: .directLAN,
            hostAddress: "192.168.1.42:47021",
            latencyMillis: 4
        )
        let tailscaleMachine = MachineSummary(
            id: "macbookpro2",
            name: "macbookpro2",
            transportLabel: "Tailscale Direct",
            status: .online,
            activeThreadCount: 2,
            routeKind: .tailscaleDirect,
            hostAddress: "100.84.12.9:47021",
            latencyMillis: 19
        )
        let relayMachine = MachineSummary(
            id: "cc-linux-01",
            name: "cc-linux-01",
            transportLabel: "Pen Relay",
            status: .degraded,
            activeThreadCount: 1,
            routeKind: .penRelay,
            hostAddress: "relay.pen.goat.si",
            latencyMillis: 88
        )
        return WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: primaryMachine,
            machines: [primaryMachine, tailscaleMachine, relayMachine],
            bots: sampleBots,
            threads: sampleThreads,
            inboxItems: sampleInboxItems,
            librarySections: sampleLibrarySections,
            hasMoreThreads: true,
            nextThreadsCursor: "cursor-page-2"
        )
    }

    public static var sampleBots: [BotRosterItem] {
        [
            BotRosterItem(
                id: "bot-main",
                name: "GOAT",
                roleSummary: "Coordinating native iOS M3-A interactive MVP",
                machineName: "mac-studio",
                activityState: .working,
                needsYou: true,
                unreadCount: 2,
                activeThreadID: "thr-ios-scaffold",
                isOwnedAgent: true,
                defaultModelLabel: "Claude Opus 4.6",
                scheduleSummary: BotScheduleSummary(
                    cadenceLabel: "Every 30m",
                    nextRunLabel: "In 14m",
                    isEnabled: true,
                    lastOutcomeLabel: "Passed 16m ago"
                )
            ),
            BotRosterItem(
                id: "bot-review",
                name: "Reviewer",
                roleSummary: "Independent PR security and architecture auditor",
                machineName: "macbookpro2",
                activityState: .idle,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: "thr-keychain",
                isOwnedAgent: true,
                defaultModelLabel: "GPT-6.3 Astra",
                scheduleSummary: BotScheduleSummary(
                    cadenceLabel: "Weekdays 09:00",
                    nextRunLabel: "Tomorrow 09:00",
                    isEnabled: true,
                    lastOutcomeLabel: "No blockers"
                )
            ),
            BotRosterItem(
                id: "bot-ci-shared",
                name: "Release Watcher",
                roleSummary: "Shared fleet CI lane monitor",
                machineName: "cc-linux-01",
                activityState: .needsAttention,
                needsYou: false,
                unreadCount: 1,
                activeThreadID: "thr-ci-nightly",
                isOwnedAgent: false,
                defaultModelLabel: "Gemini 4 Neon",
                scheduleSummary: BotScheduleSummary(
                    cadenceLabel: "Hourly",
                    nextRunLabel: "Paused",
                    isEnabled: false,
                    lastOutcomeLabel: "Paused by operator"
                )
            ),
        ]
    }

    public static var sampleThreads: [ThreadSummary] {
        [
            ThreadSummary(
                id: "thr-ios-scaffold",
                title: "M3-A SwiftUI Core Interactive MVP",
                projectName: "goat",
                machineName: "mac-studio",
                previewText: "SQLite WAL quiesce verified across 50 cycles; streaming feed anchored.",
                updatedRelativeLabel: "2m",
                runState: .running,
                unreadCount: 1,
                isPinned: true,
                isArchived: false,
                isOwnedAgent: true,
                machineID: "mac-studio"
            ),
            ThreadSummary(
                id: "thr-keychain",
                title: "Keychain Cutover Contract",
                projectName: "goat",
                machineName: "mac-studio",
                previewText: "Protected data gate waits for unlock before reading legacy items.",
                updatedRelativeLabel: "18m",
                runState: .needsApproval,
                unreadCount: 1,
                isPinned: false,
                isArchived: false,
                isOwnedAgent: true,
                machineID: "mac-studio"
            ),
            ThreadSummary(
                id: "thr-pen-route",
                title: "Direct Tailscale Route Diagnostics",
                projectName: "pen-node",
                machineName: "macbookpro2",
                previewText: "RTT dropped from 88ms relay to 19ms direct peer handshake.",
                updatedRelativeLabel: "41m",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                isArchived: false,
                isOwnedAgent: true,
                machineID: "macbookpro2"
            ),
            ThreadSummary(
                id: "thr-ci-nightly",
                title: "Nightly Simulator Build Regression",
                projectName: "goat",
                machineName: "cc-linux-01",
                previewText: "Release signing entitlement check failed on unlinked profile.",
                updatedRelativeLabel: "1h",
                runState: .failed,
                unreadCount: 2,
                isPinned: false,
                isArchived: false,
                isOwnedAgent: false,
                machineID: "cc-linux-01"
            ),
            ThreadSummary(
                id: "thr-archived-m2a",
                title: "M2-B App Identity & Entitlements Archive",
                projectName: "goat",
                machineName: "mac-studio",
                previewText: "Completed PR #6419 verification and archived.",
                updatedRelativeLabel: "2d",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                isArchived: true,
                isOwnedAgent: true,
                machineID: "mac-studio"
            ),
        ]
    }

    public static var samplePage2Threads: [ThreadSummary] {
        [
            ThreadSummary(
                id: "thr-page2-markdown",
                title: "Markdown Diff Renderer Benchmarks",
                projectName: "goat",
                machineName: "mac-studio",
                previewText: "Zero dropped frames across 400-line unified diff render.",
                updatedRelativeLabel: "3d",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                isArchived: false,
                isOwnedAgent: true,
                machineID: "mac-studio"
            ),
            ThreadSummary(
                id: "thr-page2-push",
                title: "Safe Generic Lock-Screen Push Audit",
                projectName: "pen-node",
                machineName: "macbookpro2",
                previewText: "Confirmed APNs payloads default to safe_generic.",
                updatedRelativeLabel: "4d",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                isArchived: false,
                isOwnedAgent: true,
                machineID: "macbookpro2"
            ),
        ]
    }

    public static var sampleInboxItems: [InboxDecisionItem] {
        [
            InboxDecisionItem(
                id: "dec-1",
                threadID: "thr-keychain",
                kind: .approval,
                title: "Approve production signing verification",
                summary: "Confirm the keychain access group before cutover.",
                sourceLabel: "mac-studio",
                ageLabel: "4m",
                requiresBiometricApproval: true,
                machineID: "mac-studio",
                threadTitle: "Keychain cutover",
                approval: InboxApprovalRequest(
                    detail: "security default-keychain",
                    reason: "The agent wants to read the signing keychain.",
                    appName: "codesign"
                )
            ),
            InboxDecisionItem(
                id: "dec-ask-2",
                threadID: "thr-ios-scaffold",
                kind: .userInput,
                title: "Choose default thread sort order",
                summary: "Threads can open grouped by repository or flat by activity.",
                sourceLabel: "mac-studio",
                ageLabel: "9m",
                requiresBiometricApproval: false,
                machineID: "mac-studio",
                threadTitle: "iOS scaffold",
                questions: [
                    InboxQuestion(
                        id: "layout",
                        header: "Layout",
                        question: "Pick the default layout for the Threads tab",
                        options: [
                            InboxQuestionOption(label: "Grouped by project", description: "One section per repository"),
                            InboxQuestionOption(label: "Flat chronological"),
                        ],
                        allowsCustomAnswer: true
                    ),
                ]
            ),
            InboxDecisionItem(
                id: "dec-decision-3",
                threadID: "thr-ios-scaffold",
                kind: .decision,
                title: "Ship the scaffold",
                summary: "The agent is waiting on a release call.",
                sourceLabel: "mac-studio",
                ageLabel: "12m",
                requiresBiometricApproval: false,
                machineID: "mac-studio",
                threadTitle: "iOS scaffold",
                decision: InboxDurableDecision(
                    title: "Ship the scaffold",
                    context: "Simulator build is green.",
                    options: [
                        InboxDecisionOption(id: "ship", label: "Ship", consequence: "Opens a pull request."),
                        InboxDecisionOption(id: "hold", label: "Hold"),
                    ],
                    recommendedOptionID: "hold"
                )
            ),
            InboxDecisionItem(
                id: "dec-handoff-4",
                threadID: "thr-pen-route",
                kind: .handoff,
                title: "Open the route probe",
                summary: "A desktop check is waiting.",
                sourceLabel: "macbookpro2",
                ageLabel: "32m",
                requiresBiometricApproval: false,
                machineID: "macbookpro2",
                threadTitle: "Pen route",
                handoff: InboxHandoffRequest(
                    title: "Open the route probe",
                    reason: "The probe needs a local browser.",
                    target: .browser,
                    kindLabel: "Browser",
                    stateLabel: "Pending",
                    canCancel: true
                )
            ),
            InboxDecisionItem(
                id: "dec-secret-5",
                threadID: "thr-ci-nightly",
                kind: .secret,
                title: "npm token",
                summary: "The nightly job needs a token.",
                sourceLabel: "macbookpro2",
                ageLabel: "2h",
                requiresBiometricApproval: false,
                machineID: "macbookpro2",
                threadTitle: "Nightly",
                secret: InboxSecretRequest(
                    label: "npm token",
                    reason: "Publish the nightly package.",
                    requestKind: .value,
                    placeholder: "Paste the token",
                    privacyNote: "Stored in the machine keychain."
                )
            ),
        ]
    }

    public static var sampleLibrarySections: [LibrarySectionSummary] {
        [
            LibrarySectionSummary(id: "artifacts", title: "Artifacts", subtitle: "Generated specs and visuals", sfSymbol: "square.stack.3d.up", itemCount: 8),
            LibrarySectionSummary(id: "pull-requests", title: "Pull Requests", subtitle: "Open reviews and CI checks", sfSymbol: "arrow.triangle.pull", itemCount: 4),
            LibrarySectionSummary(id: "archive", title: "Archive", subtitle: "Completed threads", sfSymbol: "archivebox", itemCount: 19),
        ]
    }

    public static var sampleMessagesByThreadID: [String: [ThreadMessageItem]] {
        [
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
                    authorLabel: "GOAT",
                    body: """
                    ## Verification Summary

                    SQLite WAL quiesce verified across 50 background/foreground cycles with zero open handles.

                    ```swift
                    let policy = SQLiteSuspensionPolicy.nativeDefault
                    assert(policy.noCheckpointOnClose)
                    assert(policy.mmapSizeBytes == 0)
                    ```
                    """,
                    timestampLabel: "12:42",
                    isStreaming: false,
                    toolCalls: [
                        ThreadToolCallCard(
                            id: "tc-1",
                            toolName: "swift test --filter GoatSuspensionDriverTests",
                            status: .succeeded,
                            durationLabel: "0.08s",
                            argumentsPreview: "cycles=50 timeoutMs=1500",
                            outputPreview: "Executed 8 tests, with 0 failures"
                        ),
                    ],
                    diffPreview: ThreadDiffPreview(
                        id: "diff-1",
                        filePath: "apps/mobile-ios/Sources/Cutover/GoatSuspensionDriver.swift",
                        additions: 6,
                        deletions: 2,
                        unifiedDiff: """
                        @@ -84,4 +84,8 @@
                        - let deadline = Date().addingTimeInterval(5.0)
                        + let generation = currentGeneration
                        + scheduleGraceExpiration(for: generation, seconds: 5.0)
                        """
                    )
                ),
                ThreadMessageItem(
                    id: "msg-3",
                    role: .assistant,
                    authorLabel: "GOAT",
                    body: "Ready to finalize the Threads tab default grouping.",
                    timestampLabel: "12:43",
                    isStreaming: true,
                    askRequest: ThreadAskRequestCard(
                        decisionID: "dec-ask-2",
                        question: "Pick the default layout for the Threads tab:",
                        options: ["Grouped by project", "Flat chronological"],
                        allowCustomAnswer: true
                    )
                ),
            ],
            "thr-keychain": [
                ThreadMessageItem(
                    id: "msg-k1",
                    role: .assistant,
                    authorLabel: "Reviewer",
                    body: "Confirm U9ATA49N28 Keychain access group configuration before cutover.",
                    timestampLabel: "12:24",
                    isStreaming: false,
                    inlineApproval: ThreadInlineApprovalCard(
                        decisionID: "dec-1",
                        title: "Approve production signing verification",
                        summary: "Applies team U9ATA49N28 access group for si.goat.goat2.mobile.",
                        requiresBiometricApproval: true
                    ),
                    // Two questions, one of them multi-select, whose options send values apart from their labels.
                    askRequest: ThreadAskRequestCard(
                        decisionID: "dec-ask-3",
                        questions: [
                            ThreadUserInputQuestion(
                                id: "scope",
                                header: "Access group",
                                question: "Which targets share the Keychain group?",
                                options: [
                                    ThreadUserInputOption(label: "App", value: "app", description: "si.goat.goat2.mobile"),
                                    ThreadUserInputOption(label: "Widget", value: "widget", description: "Lock Screen widget extension"),
                                    ThreadUserInputOption(label: "Share extension", value: "share"),
                                ],
                                multiSelect: true,
                                allowCustomAnswer: false
                            ),
                            ThreadUserInputQuestion(
                                id: "timing",
                                header: "Rollout",
                                question: "When should the new group ship?",
                                options: [
                                    ThreadUserInputOption(label: "Next TestFlight", value: "testflight"),
                                    ThreadUserInputOption(label: "After review", value: "after-review"),
                                ]
                            ),
                        ],
                        dismissible: true
                    )
                ),
            ],
        ]
    }
}
