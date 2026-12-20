import Foundation

// MARK: - Fixtures

/// Rich, deterministic preview data covering every row kind, approval state and routine shape.
public enum GoatBotFullFixtures {
    /// 2026-12-25 09:41 UTC.
    public static let referenceDate = Date(timeIntervalSince1970: 1_798_191_660)

    public static var clock: GoatBotClock {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC") ?? .gmt
        return GoatBotClock(calendar: calendar, locale: Locale(identifier: "en_US"))
    }

    private static func at(_ minutesFromReference: Double) -> Date {
        referenceDate.addingTimeInterval(minutesFromReference * 60)
    }

    public static let bots: [GoatBotFullBot] = [
        GoatBotFullBot(
            id: "bot-goat",
            name: "GOAT Bot",
            machineName: "mac-studio",
            machineID: "mac-studio",
            isConnected: true,
            chats: [
                GoatBotChat(id: "chat-main", title: "GOAT Bot"),
                GoatBotChat(id: "chat-release", title: "Release notes"),
            ],
            isMain: true
        ),
        GoatBotFullBot(
            id: "bot-review",
            name: "Review Bot",
            machineName: "macmini",
            machineID: "macmini",
            isConnected: true,
            chats: [GoatBotChat(id: "chat-review", title: "Review Bot")]
        ),
        GoatBotFullBot(
            id: "bot-docs",
            name: "Docs Bot",
            machineName: "pen-cc",
            machineID: "pen-cc",
            isConnected: false,
            chats: [GoatBotChat(id: "chat-docs", title: "Docs Bot")]
        ),
    ]

    public static let commandApproval = GoatBotApproval(
        requestID: "req-ci-1",
        threadTitle: "Fix flaky checkout test",
        requestKind: .command,
        detail: "pnpm --filter @goat2/web test -- checkout.spec.ts",
        reason: "Runs the changed test file once to confirm the fix."
    )

    public static let artifact = GoatBotArtifactRef(
        artifactID: "art-release-notes",
        title: "Release notes draft",
        version: 3,
        machineLabel: "mac-studio"
    )

    public static func chat(botID: String, chatID: String) -> GoatBotChatSnapshot {
        switch (botID, chatID) {
        case ("bot-goat", "chat-main"):
            return GoatBotChatSnapshot(
                botID: botID,
                chatID: chatID,
                rows: [
                    GoatBotChatRow(
                        id: "b-brief",
                        kind: .bot,
                        text: "Two pull requests need your review and CI on **goat2** is green.",
                        createdAt: at(-1_500),
                        isProactive: true
                    ),
                    GoatBotChatRow(
                        id: "u-1",
                        kind: .user,
                        text: "Can you fix the flaky checkout test?",
                        createdAt: at(-30),
                        delivery: .read(at: at(-29))
                    ),
                    GoatBotChatRow(
                        id: "b-1",
                        kind: .bot,
                        text: "On it. The test races the payment mock:\n\n```ts\nawait mock.ready()\n```\n\n- waits for the mock\n- runs once",
                        createdAt: at(-29)
                    ),
                    GoatBotChatRow(id: "a-1", kind: .artifact(artifact), text: "", createdAt: at(-28)),
                    GoatBotChatRow(
                        id: "u-2",
                        kind: .user,
                        text: "Ship the notes when CI passes.",
                        createdAt: at(-5),
                        delivery: .failed(rejection: nil, reason: .connection)
                    ),
                    GoatBotChatRow(
                        id: "b-2",
                        kind: .bot,
                        text: "Running the checkout suite now",
                        createdAt: at(-1),
                        isStreaming: true
                    ),
                ],
                approvals: [commandApproval],
                liveStatus: .working,
                turnRunning: true,
                briefing: briefing
            )
        default:
            let title = bots.first(where: { $0.id == botID })?.name ?? "Bot"
            return GoatBotChatSnapshot(
                botID: botID,
                chatID: chatID,
                rows: [
                    GoatBotChatRow(id: "\(chatID)-u", kind: .user, text: "Status?", createdAt: at(-10)),
                    GoatBotChatRow(id: "\(chatID)-b", kind: .bot, text: "\(title) is idle.", createdAt: at(-9)),
                ]
            )
        }
    }

    public static let briefing = GoatBotBriefing(
        id: "brief-1",
        kind: .morningBriefing,
        title: "Good morning",
        summary: "2 reviews waiting, 1 failed run overnight.",
        items: [
            GoatBotBriefingItem(
                causeKey: "pr-6472",
                sourceLabel: "GitHub",
                title: "PR #6472 needs your review",
                summary: "Native iOS design system and picker.",
                whySurfaced: "You are a requested reviewer.",
                threadID: "thr-6472",
                externalURL: URL(string: "https://github.com/example/goat/pull/6472")
            ),
        ],
        trigger: .schedule,
        sourcesScanned: ["GitHub", "Slack"]
    )

    public static func home(botID: String, routineAccess: GoatBotRoutineAccess = .readOnly) -> GoatBotHomeSnapshot {
        let machine = bots.first(where: { $0.id == botID })?.machineName ?? "mac-studio"
        guard botID == "bot-goat" else {
            return GoatBotHomeSnapshot(botID: botID, machineLabel: machine, routines: [], channels: .ready([]), routineAccess: routineAccess)
        }
        return GoatBotHomeSnapshot(
            botID: botID,
            machineLabel: machine,
            routines: [
                GoatBotRoutine(
                    id: "rt-brief",
                    title: "Morning briefing",
                    prompt: "Summarize open PRs, CI failures and my calendar.",
                    schedule: .daily(weekdays: [1, 2, 3, 4, 5], timeOfDay: "08:00"),
                    enabled: true,
                    nextRunAt: at(22 * 60),
                    lastRun: GoatBotRoutineLastRun(at: at(-100), status: "completed"),
                    recentRuns: [
                        GoatBotRoutineRun(
                            firingID: "f5",
                            status: "completed",
                            origin: .schedule,
                            requestedAt: at(-100),
                            completedAt: at(-99),
                            replyText: """
                            2 reviews waiting.
                            #6543 Bots tab: CI queued, evidence uploaded.
                            #6544 Inbox tab: CI queued, evidence uploaded.
                            CI: the native iOS job is new on goat2.
                            Calendar: design review at 11:00.
                            Calendar: 1:1 at 15:30.
                            Nothing else needs you this morning.
                            """
                        ),
                        GoatBotRoutineRun(firingID: "f4", status: "completed", quiet: true, origin: .schedule, requestedAt: at(-1_540), completedAt: at(-1_539)),
                        GoatBotRoutineRun(firingID: "f3", status: "failed", dispatchFailed: true, origin: .schedule, requestedAt: at(-2_980)),
                        GoatBotRoutineRun(firingID: "f2", status: "cancelled", origin: .manual, requestedAt: at(-4_420), completedAt: at(-4_419)),
                    ]
                ),
                GoatBotRoutine(
                    id: "rt-ci",
                    title: "CI watch",
                    prompt: "Check CI on goat2 and report failures.",
                    schedule: .interval(everySeconds: 1_800),
                    enabled: true,
                    nextRunAt: at(12),
                    lastRun: GoatBotRoutineLastRun(at: at(-18), status: "failed", error: "lidge runner offline\nretrying"),
                    recentRuns: [
                        GoatBotRoutineRun(firingID: "c2", status: "running", origin: .schedule, requestedAt: at(-18)),
                        GoatBotRoutineRun(firingID: "c1", status: "failed", origin: .schedule, requestedAt: at(-48), completedAt: at(-47), replyText: "lidge runner offline"),
                    ]
                ),
                GoatBotRoutine(
                    id: "rt-hook",
                    title: "Deploy hook",
                    prompt: "Summarize each deploy.",
                    schedule: .webhook,
                    enabled: true
                ),
                GoatBotRoutine(
                    id: "rt-weekly",
                    title: "Weekly digest",
                    prompt: "Write the weekly digest.",
                    schedule: .daily(weekdays: [5], timeOfDay: "17:00"),
                    enabled: false,
                    recentRunsIncomplete: true
                ),
            ],
            channels: .ready([
                GoatBotChannelConnection(id: "ch-slack", kind: .slack, isConnected: true),
                GoatBotChannelConnection(id: "ch-discord", kind: .discord, isConnected: true),
                GoatBotChannelConnection(id: "ch-telegram", kind: .telegram, isConnected: false),
            ]),
            routineAccess: routineAccess
        )
    }
}
