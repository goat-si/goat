package si.goat.mobile.features.settings.memory

import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.pages.SettingsPage
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.pages.info
import si.goat.mobile.features.settings.pages.page
import si.goat.mobile.features.settings.pages.section

/**
 * Memory page (RN apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:186-223, 275-308, 1484-1515,
 * MemoryV2Screen.tsx:943-957).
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
        val items = snapshot.memory.filter { it.environmentId == envId }
        val rows = items.map { memoryForgetControl(it, disableForget) }
        val sections = headerSections + if (rows.isEmpty()) emptyList() else listOf(section(*rows.toTypedArray(), title = hostTitle))
        return page(
            route = SettingsRoute.MEMORY,
            sections = sections,
            emptyTitle = if (rows.isEmpty()) "No memories found" else null,
            emptyDetail = if (rows.isEmpty()) hostTitle else null,
        )
    }

    val untagged = snapshot.memory.filter { it.environmentId == null }
    if (untagged.isNotEmpty()) {
        return page(
            route = SettingsRoute.MEMORY,
            sections = headerSections + listOf(section(*untagged.map { memoryForgetControl(it, disableForget) }.toTypedArray())),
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
        effect = SettingsActionEffect.Confirm(SettingsConfirmation.ForgetMemory(item.id, item.imported)),
    )
