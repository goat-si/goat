import Foundation

/// Deterministic seed data for `PreviewGoatCoreClient` (strictly for tests & explicit Preview/Demo mode).
public enum PreviewGoatCoreFixtures {
    public static var sampleModels: [ComposerModelOption] {
        [
            ComposerModelOption(
                id: "claude-opus-4-6",
                displayName: "Claude Opus 4.6",
                providerLabel: "Anthropic",
                optionDescriptors: [
                    .boolean(id: "fastMode", label: "Fast Mode", currentValue: false),
                    .boolean(id: "persistenceMode", label: "Persistence", currentValue: false),
                ],
                supportedRuntimeModes: [.approvalRequired, .fullAccess]
            ),
            ComposerModelOption(
                id: "gpt-6-3-astra",
                displayName: "GPT-6.3 Astra",
                providerLabel: "OpenAI",
                optionDescriptors: [
                    .select(
                        id: "serviceTier",
                        label: "Service Tier",
                        options: [
                            ProviderOptionChoice(id: "default", label: "Standard", isDefault: true),
                            ProviderOptionChoice(id: "fast", label: "Fast", description: "1.5x faster"),
                            ProviderOptionChoice(id: "ultrafast", label: "Ultrafast", description: "Even faster, more expensive"),
                        ],
                        currentValue: "default"
                    )
                ]
            ),
            ComposerModelOption(id: "gemini-4-neon", displayName: "Gemini 4 Neon", providerLabel: "Google"),
        ]
    }

    /// Provider slash commands for the preview thread's cwd, in host order (RN `slashCommands`).
    public static var sampleProviderSlashCommands: [ComposerProviderSlashCommand] {
        [
            ComposerProviderSlashCommand(name: "compact", description: "Summarize the conversation to free context"),
            ComposerProviderSlashCommand(name: "review", description: "Review the current changes"),
        ]
    }

    public static var sampleMachines: [MachineSummary] {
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
        return [primaryMachine, tailscaleMachine, relayMachine]
    }

    public static var sampleSnapshot: WorkspaceSnapshot {
        let machines = sampleMachines
        let primaryMachine = machines[0]
        return WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: primaryMachine,
            machines: machines,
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
                machineID: "mac-studio",
                activityState: .working,
                needsYou: false,
                unreadCount: 2,
                activeThreadID: "thr-ios-scaffold",
                isOwnedAgent: true,
                workingStartedAt: Date().addingTimeInterval(-12 * 60)
            ),
            BotRosterItem(
                id: "bot-review",
                name: "Reviewer",
                roleSummary: "Independent PR security and architecture auditor",
                machineID: "macbookpro2",
                activityState: .idle,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: "thr-keychain",
                isOwnedAgent: true,
                latestAnswerExcerpt: "Reviewed **#6613**: two P2s, no blockers."
            ),
            BotRosterItem(
                id: "bot-ci-shared",
                name: "Release Watcher",
                roleSummary: "Shared fleet CI lane monitor",
                machineID: "cc-linux-01",
                activityState: .needsAttention,
                needsYou: true,
                unreadCount: 1,
                activeThreadID: "thr-ci-nightly",
                isOwnedAgent: false
            ),
            // Rows below the pinned faces, one in each state the status line formats from host values.
            BotRosterItem(
                id: "bot-builder",
                name: "Site Builder",
                roleSummary: "Keeps the nightly builds green",
                machineID: "mac-studio",
                activityState: .working,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: nil,
                workingStartedAt: Date().addingTimeInterval(-47 * 60)
            ),
            BotRosterItem(
                id: "bot-triage",
                name: "Triage",
                roleSummary: "Sorts incoming issues",
                machineID: "macbookpro2",
                activityState: .idle,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: nil,
                ownedAskCount: 2
            ),
            BotRosterItem(
                id: "bot-scribe",
                name: "Scribe",
                roleSummary: "Writes release notes",
                machineID: "mac-studio",
                activityState: .idle,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: nil,
                latestAnswerExcerpt: "Release notes for **2.9** are drafted in [the doc](https://example.com/notes)."
            ),
            BotRosterItem(
                id: "bot-watch",
                name: "Watcher",
                roleSummary: "Watches the deploy queue",
                machineID: "cc-linux-01",
                activityState: .needsAttention,
                needsYou: true,
                unreadCount: 0,
                activeThreadID: nil
            ),
        ]
    }

    public static var sampleThreads: [ThreadSummary] {
        previewThreads(sampleThreadRecords)
    }

    public static var samplePage2Threads: [ThreadSummary] {
        previewThreads(samplePage2ThreadRecords)
    }

    public static var sampleInboxItems: [InboxDecisionItem] {
        [
            InboxDecisionItem(
                id: "dec-1",
                threadID: "thr-keychain",
                kind: .approval,
                title: "Approve production signing verification",
                summary: "Confirm the keychain access group before cutover.",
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
                requiresBiometricApproval: false,
                machineID: "mac-studio",
                threadTitle: "iOS scaffold",
                questions: [
                    InboxQuestion(
                        // The same request as the thread's ask card for dec-ask-2, whose one question carries the
                        // request id, so an answer sent from the Inbox reaches that card.
                        id: "dec-ask-2",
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
                    timestampLabel: "",
                    isStreaming: false,
                    createdAt: feedReferenceDate,
                    updatedAt: feedReferenceDate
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
                    timestampLabel: "",
                    isStreaming: false,
                    createdAt: feedReferenceDate.addingTimeInterval(58),
                    updatedAt: feedReferenceDate.addingTimeInterval(64),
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
                    timestampLabel: "",
                    isStreaming: true,
                    createdAt: feedReferenceDate.addingTimeInterval(160),
                    updatedAt: feedReferenceDate.addingTimeInterval(160),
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
                    timestampLabel: "",
                    isStreaming: false,
                    createdAt: feedReferenceDate.addingTimeInterval(-1_020),
                    updatedAt: feedReferenceDate.addingTimeInterval(-1_020),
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
            "thr-ci-nightly": [
                ThreadMessageItem(
                    id: "msg-ci-1",
                    role: .user,
                    authorLabel: "You",
                    body: "Compare the simulator screenshot against the build report before retrying the nightly lane.",
                    timestampLabel: "",
                    isStreaming: false,
                    createdAt: feedReferenceDate.addingTimeInterval(-3_540),
                    updatedAt: feedReferenceDate.addingTimeInterval(-3_540),
                    attachments: [
                        ThreadMessageAttachment(
                            id: "att-ci-img-1",
                            kind: .image,
                            name: "nightly-sim-failure.png",
                            mimeType: "image/png",
                            sizeBytes: 248_320
                        ),
                        ThreadMessageAttachment(
                            id: "att-ci-file-1",
                            kind: .file,
                            name: "nightly-build-report.pdf",
                            mimeType: "application/pdf",
                            sizeBytes: 1_572_864
                        ),
                    ]
                ),
            ],
        ]
    }
}
