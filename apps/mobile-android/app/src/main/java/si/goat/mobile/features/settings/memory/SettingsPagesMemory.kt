package si.goat.mobile.features.settings.memory

import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsPage
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.choice
import si.goat.mobile.features.settings.pages.info
import si.goat.mobile.features.settings.pages.page
import si.goat.mobile.features.settings.pages.section
import si.goat.mobile.features.settings.pages.selected
import si.goat.mobile.features.settings.pages.toggle

/**
 * Memory V2 page (RN apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:186-223, 275-308, 1484-1515,
 * MemoryV2Screen.tsx:240-960): machine chooser, `Overview | History | Configure`, Search, Editor, and Forget + Undo.
 */
internal fun memory(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi = SettingsPageUi()): SettingsPage {
    val envId = ui.memoryEnvironmentId
    val headerSections = buildList {
        ui.interruptedMemoryUndo?.let { notice ->
            add(
                section(
                    info(
                        id = "memory.undo.interrupted",
                        label = SettingsMemoryPresentation.INTERRUPTED_TITLE,
                        value = "",
                        subtitle = SettingsMemoryPresentation.interruptedMessage(notice),
                    ),
                    SettingsControl.Action(
                        id = SettingsMemoryPresentation.DISMISS_INTERRUPTED_ID,
                        label = SettingsMemoryPresentation.DISMISS_LABEL,
                        effect = SettingsActionEffect.Mutate,
                    ),
                    title = SettingsMemoryPresentation.INTERRUPTED_TITLE,
                ),
            )
        }
        val undo = ui.memoryUndo
        if (undo != null && (envId == null || undo.environmentId == envId)) {
            val undoControls = buildList {
                add(
                    SettingsControl.Action(
                        id = SettingsMemoryPresentation.UNDO_ACTION_ID,
                        label = SettingsMemoryPresentation.undoPrimaryLabel(undo),
                        subtitle = if (undo.failed) SettingsMemoryPresentation.RESTORE_FAILED_LINE else null,
                        effect = SettingsActionEffect.Mutate,
                    ),
                )
                if (undo.queued && undo.failed) {
                    add(
                        SettingsControl.Action(
                            id = SettingsMemoryPresentation.UNDO_CANCEL_ID,
                            label = SettingsMemoryPresentation.CANCEL_LABEL,
                            effect = SettingsActionEffect.Mutate,
                        ),
                    )
                }
            }
            add(
                section(
                    *undoControls.toTypedArray(),
                    title = SettingsMemoryPresentation.undoBannerTitle(undo),
                    footer = SettingsMemoryPresentation.undoFooter(undo),
                ),
            )
        }
    }

    val disableForget = ui.memoryUndo?.queued == true
    if (envId != null) {
        val env = snapshot.environments.firstOrNull { it.id == envId }
        val hostTitle = env?.label ?: envId
        if (env != null && !env.connected) {
            return page(
                route = SettingsRoute.MEMORY,
                sections = headerSections,
                emptyTitle = "Reconnect this environment to manage its memory.",
                emptyDetail = hostTitle,
            )
        }
        val tabControl = choice(
            id = SettingsMemoryV2ControlIds.TAB_CHOICE,
            label = "Memory view",
            options = SettingsMemoryV2Tab.entries.map { it.label },
            selected = selected(SettingsMemoryV2Tab.entries, ui.memoryV2Tab),
        )
        return when (ui.memoryV2Tab) {
            SettingsMemoryV2Tab.OVERVIEW -> {
                val items = snapshot.memory.filter { it.environmentId == envId }
                val forgetRows = items.map { memoryForgetControl(it, disableForget) }
                val overviewControls = buildList<SettingsControl> {
                    add(tabControl)
                    add(
                        SettingsControl.TextInput(
                            id = SettingsMemoryV2ControlIds.SEARCH_QUERY,
                            label = "Search memory",
                            placeholder = "Search memory...",
                            actionLabel = "Search",
                        ),
                    )
                    add(
                        info(
                            id = SettingsMemoryV2ControlIds.OVERVIEW_SUMMARY,
                            label = "Memory files",
                            value = if (items.size == 1) "1 file" else "${items.size} files",
                            subtitle = "Tap any memory file to read or edit its contents.",
                        ),
                    )
                    addAll(forgetRows)
                }
                val sections = headerSections + listOf(section(*overviewControls.toTypedArray(), title = hostTitle))
                page(
                    route = SettingsRoute.MEMORY,
                    sections = sections,
                    emptyTitle = if (forgetRows.isEmpty()) "No memories found" else null,
                    emptyDetail = if (forgetRows.isEmpty()) hostTitle else null,
                )
            }

            SettingsMemoryV2Tab.HISTORY -> {
                val historyControls = buildList<SettingsControl> {
                    add(tabControl)
                    add(
                        choice(
                            id = SettingsMemoryV2ControlIds.HISTORY_FILTER,
                            label = "Filter history",
                            options = SettingsMemoryV2HistoryFilter.entries.map { it.label },
                            selected = selected(SettingsMemoryV2HistoryFilter.entries, ui.memoryV2HistoryFilter),
                        ),
                    )
                    ui.memoryV2HistoryRuns.forEach { run ->
                        val meta = listOfNotNull(
                            run.kind.replaceFirstChar { it.uppercase() },
                            run.deviceLabel.takeIf { it.isNotBlank() },
                            run.at.takeIf { it.isNotBlank() },
                        ).joinToString(" · ")
                        add(info("memory.history.${run.runId}", run.summary, run.kind, meta))
                    }
                }
                page(
                    route = SettingsRoute.MEMORY,
                    sections = headerSections + listOf(section(*historyControls.toTypedArray(), title = hostTitle)),
                    emptyTitle = if (ui.memoryV2HistoryRuns.isEmpty()) "No memory history yet" else null,
                    emptyDetail = if (ui.memoryV2HistoryRuns.isEmpty()) hostTitle else null,
                )
            }

            SettingsMemoryV2Tab.CONFIGURE -> {
                val cfg = ui.memoryV2Config
                val configControls = buildList<SettingsControl> {
                    add(tabControl)
                    add(
                        toggle(
                            id = SettingsMemoryV2ControlIds.CONFIG_ENABLED,
                            label = "Memory enabled",
                            checked = cfg.memoryEnabled,
                            subtitle = "Allow agents on $hostTitle to read and update memory.",
                        ),
                    )
                    add(
                        choice(
                            id = SettingsMemoryV2ControlIds.CONFIG_RETENTION,
                            label = "Episodic retention",
                            options = SettingsMemoryV2Retention.entries.map { it.label },
                            selected = selected(SettingsMemoryV2Retention.entries, cfg.retention),
                        ),
                    )
                    add(
                        toggle(
                            id = SettingsMemoryV2ControlIds.CONFIG_DREAM_ENABLED,
                            label = "Dreaming",
                            checked = cfg.dreamEnabled,
                            subtitle = "Periodically consolidate recent episodic notes into durable facts.",
                        ),
                    )
                    add(
                        toggle(
                            id = SettingsMemoryV2ControlIds.CONFIG_DREAM_L1_APPROVAL,
                            label = "Require approval for core changes",
                            checked = cfg.dreamRequireL1Approval,
                            subtitle = "Ask before Dreaming edits core memory files.",
                        ),
                    )
                    snapshot.goatBot.members.forEach { member ->
                        add(
                            toggle(
                                id = SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX + member.id,
                                label = "Isolate ${member.name}'s memory",
                                checked = member.excludeSharedMemory,
                                subtitle = "Exclude shared memory from ${member.name}",
                            ),
                        )
                    }
                }
                page(
                    route = SettingsRoute.MEMORY,
                    sections = headerSections + listOf(section(*configControls.toTypedArray(), title = hostTitle)),
                )
            }
        }
    }

    val untagged = snapshot.memory.filter { it.environmentId == null }
    if (untagged.isNotEmpty()) {
        return page(
            route = SettingsRoute.MEMORY,
            sections = headerSections + listOf(section(*untagged.map { memoryForgetControl(it, disableForget) }.toTypedArray())),
        )
    }

    if (snapshot.environments.isNotEmpty()) {
        val chooserRows = snapshot.environments.map { env ->
            SettingsControl.Action(
                id = SettingsMemoryV2ControlIds.SELECT_ENV_PREFIX + env.id,
                label = env.label,
                subtitle = if (env.connected) "Manage memory" else "Offline — reconnect to manage",
                enabled = env.connected,
                effect = SettingsActionEffect.Mutate,
            )
        }
        return page(
            route = SettingsRoute.MEMORY,
            sections = headerSections + listOf(section(*chooserRows.toTypedArray(), title = "Choose a machine")),
        )
    }

    return page(
        route = SettingsRoute.MEMORY,
        sections = headerSections,
        emptyTitle = "Choose the environment whose memory you want to manage.",
        emptyDetail = "Missing an environment? Connect it or update its server to use Memory.",
    )
}

private fun memoryForgetControl(item: SettingsMemoryItem, disableForget: Boolean): SettingsControl.Action =
    SettingsControl.Action(
        id = "memory.forget." + item.id,
        label = "Forget",
        subtitle = item.text,
        destructive = true,
        enabled = !item.forgetPending && !disableForget,
        effect = SettingsActionEffect.Confirm(SettingsConfirmation.ForgetMemory(item.id, item.imported, environmentId = item.environmentId)),
    )
