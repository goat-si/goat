package si.goat.mobile.features.settings.pages

import si.goat.mobile.features.settings.SettingsFollowUpBehavior
import si.goat.mobile.features.settings.SettingsProjectGrouping
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsToolCallVisibility

/**
 * Project grouping, thread behavior and follow-up pages.
 * RN truth:
 * - apps/mobile/src/features/settings/SettingsProjectGroupingRouteScreen.tsx:17-75
 * - apps/mobile/src/features/settings/SettingsThreadsRouteScreen.tsx:38-332
 * - apps/mobile/src/features/settings/SettingsFollowUpRouteScreen.tsx:15-78
 */
internal const val HOST_ONLY_NOTE = "Change this on the computer. A phone can only read it."

/** The host refuses these from a phone (crates/goat2-host-ws/src/ws/phone_policy.rs:656-710). */
private fun SettingsControl.Toggle.readOnly() = copy(enabled = false)

internal fun grouping(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.PROJECT_GROUPING,
    listOf(
        section(
            choice(
                id = SettingsControlIds.GROUPING_MODE,
                label = "Project grouping",
                options = SettingsProjectGrouping.entries.map { it.label },
                selected = selected(SettingsProjectGrouping.entries, snapshot.grouping),
                optionDescriptions = SettingsProjectGrouping.entries.map { it.description },
            ),
        ),
    ),
)

internal fun threads(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi = SettingsPageUi()): SettingsPage {
    val prefs = snapshot.threadBehavior
    val projectSelected = ui.scope.selectedProjectKey != null
    val autoSettleControls = buildList {
        add(toggle(SettingsControlIds.THREAD_AUTO_SETTLE_MERGED, "Auto-settle merged threads", prefs.autoSettleMerged).readOnly())
        // GOAT 2 has no such setting to show or change. Only a computer that reports one gets the row.
        if (!prefs.autoSettleInactiveReported) return@buildList
        add(toggle(SettingsControlIds.THREAD_AUTO_SETTLE_INACTIVE, "Auto-settle inactive threads", prefs.autoSettleInactive).readOnly())
        // RN SettingsThreadsRouteScreen.tsx:227-239: hide Inactive days when auto-settle inactive is off.
        if (prefs.autoSettleInactive) {
            add(SettingsControl.Stepper(SettingsControlIds.THREAD_INACTIVE_DAYS, "Inactive days", prefs.inactiveDays, 1..90, enabled = false))
        }
    }
    val sections = buildList {
        add(
            section(
                toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, "Use last project", prefs.useLastProject),
                title = "New threads",
            ),
        )
        add(
            section(
                toggle(
                    SettingsControlIds.THREAD_SHOW_GOAT_BOT,
                    "Show GOAT Bot threads",
                    prefs.showGoatBotThreads,
                    "List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device.",
                ),
                title = "Thread list",
            ),
        )
        if (snapshot.environments.any { it.connected }) {
            add(
                section(
                    toggle(
                        SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS,
                        "Prompt suggestions",
                        snapshot.keyboard.promptSuggestions,
                        "After a reply, show a likely next prompt above the empty composer. Tap it to fill the composer; it is never sent for you.",
                    ),
                    title = "Composer",
                ),
            )
        }
        if (!projectSelected) {
            add(
                section(
                    toggle(
                        SettingsControlIds.THREAD_RESUME_LIMITS,
                        "Resume after usage limits",
                        prefs.resumeAfterUsageLimits,
                        "Automatically resume threads when their usage limits reset. You can cancel auto-resume in each thread.",
                    ).readOnly(),
                    toggle(
                        SettingsControlIds.THREAD_SNOOZE,
                        "Snooze until limits reset",
                        prefs.snoozeUntilLimitsReset,
                        "Snooze threads until their usage limits reset. Enable auto-resume to continue the agent after the reset.",
                    ).readOnly(),
                    title = "Usage limits",
                    footer = HOST_ONLY_NOTE,
                ),
            )
        }
        add(section(*autoSettleControls.toTypedArray(), title = "Auto-settle", footer = HOST_ONLY_NOTE))
        add(
            section(
                toggle(SettingsControlIds.THREAD_WORKING_SECTION, "Working section", prefs.workingSection),
                title = "Beta",
                footer = "Order active threads by when each last came back to you. Running work stays in Priority at the top of the list. While this is on, active threads cannot be moved.",
            ),
        )
        add(
            section(
                choice(
                    SettingsControlIds.THREAD_TOOL_CALLS,
                    "Tool calls in chat",
                    SettingsToolCallVisibility.entries.map { it.label },
                    selected(SettingsToolCallVisibility.entries, prefs.toolCalls),
                ),
                title = "Beta: Tool calls in chat",
                footer = "Hide the commands, edits, and searches agents run, so a thread reads like a conversation. Hide successful keeps calls that fail. Zen also hides the agent's in-between messages and shows only final answers. Approvals, questions, and errors always show.",
            ),
        )
    }
    return page(SettingsRoute.THREAD_BEHAVIOR, sections)
}

internal fun followUps(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.FOLLOW_UPS,
    listOf(
        section(
            choice(
                id = SettingsControlIds.FOLLOW_UP_BEHAVIOR,
                label = "Follow-ups",
                options = SettingsFollowUpBehavior.entries.map { it.label },
                selected = selected(SettingsFollowUpBehavior.entries, snapshot.followUp),
                optionDescriptions = SettingsFollowUpBehavior.entries.map { it.description },
            ),
            title = "While the agent is running",
            footer = "Long-press the send button to use the other option for a single message. With a hardware keyboard, hold Control while sending.",
        ),
    ),
)
