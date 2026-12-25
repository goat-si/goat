package si.goat.mobile.features.settings.pages

import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.features.settings.SettingsColorScheme
import si.goat.mobile.features.settings.SettingsDesktopGrace
import si.goat.mobile.features.settings.SettingsFinishedTurnAlerts
import si.goat.mobile.features.settings.SettingsLocale
import si.goat.mobile.features.settings.SettingsNotificationPermission
import si.goat.mobile.features.settings.SettingsNotificationPrefs
import si.goat.mobile.features.settings.notifications.SettingsNotificationsModel
import si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.notifications.agentAlertScopeSection
// Interface pages: notifications, appearance, language, navigation tabs, microphone.

/**
 * Notifications page (RN SettingsNotificationsRouteScreen.tsx:7-20,
 * GoatBotLocalNotificationsSettings.tsx:40-110, HostNotificationSettingsSection.tsx:98-229).
 */
internal fun notifications(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi = SettingsPageUi()): SettingsPage {
    val prefs = snapshot.notifications
    val copy = ui.notificationsCopy
    val localControls = localNotificationControls(prefs, ui)
    val sections = buildList {
        add(section(*localControls.toTypedArray(), title = "GOAT Bot"))
        agentAlertScopeSection(snapshot, ui)?.let(::add)
        if (SettingsNotificationsModel.isHostConnected(snapshot)) {
            // RN HostNotificationSettingsSection.tsx:141,156-243: disabled while the computer cannot be written or a
            // save runs; the choices carry no label of their own under their section title (N14-203, N14-204).
            val writable = prefs.canWriteNotifications && !ui.mutating
            fun SettingsControl.gated(): SettingsControl = when (this) {
                is SettingsControl.Toggle -> copy(enabled = writable)
                is SettingsControl.Choice -> copy(enabled = writable)
                else -> this
            }
            val quietSubtitle = if (prefs.quietHoursEnabled) {
                "${prefs.quietStart} – ${prefs.quietEnd}"
            } else {
                "Mute non-urgent alerts during your scheduled quiet window."
            }
            val deliveryControls = buildList {
                add(toggle(SettingsControlIds.NOTIFICATIONS_QUIET, "Quiet hours", prefs.quietHoursEnabled, quietSubtitle))
                if (prefs.quietHoursEnabled) {
                    add(
                        choice(
                            SettingsControlIds.NOTIFICATIONS_QUIET_PRESET,
                            "",
                            SettingsNotificationsModel.QUIET_WINDOW_PRESETS.map { it.label },
                            SettingsNotificationsModel.selectedQuietPresetIndex(prefs.quietStart, prefs.quietEnd),
                        ),
                    )
                    add(
                        toggle(
                            SettingsControlIds.NOTIFICATIONS_NEEDS_YOU,
                            "Needs you bypasses quiet hours",
                            prefs.needsYouBypassesQuietHours,
                            "Still alert for approvals, questions, and sign-in codes.",
                        ),
                    )
                }
                add(
                    toggle(
                        SettingsControlIds.NOTIFICATIONS_ONLY_AWAY,
                        "Only notify my phone when I'm away",
                        prefs.onlyWhenAway,
                        if (prefs.onlyWhenAway) {
                            "Alerts wait while you use your computer and arrive when you step away."
                        } else {
                            "Your phone gets alerts even while your computer is on or in use."
                        },
                    ),
                )
            }
            add(
                SettingsPageSection(
                    title = "Delivery & quiet hours",
                    controls = deliveryControls.map { it.gated() },
                    error = ui.hostDeliveryError?.let(copy::errorText),
                ),
            )
            // Host push/desktop preview redaction (PR #6886, HostNotificationSettings.hidePreviews).
            add(
                section(
                    toggle(
                        SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS,
                        "Hide notification previews",
                        prefs.hidePreviews,
                        "Hide message snippets in push and desktop notifications, showing a generic update instead.",
                    ).gated(),
                    title = "Privacy",
                ),
            )
            add(
                section(
                    choice(
                        SettingsControlIds.NOTIFICATIONS_FINISHED,
                        "",
                        SettingsFinishedTurnAlerts.entries.map { it.label },
                        selected(SettingsFinishedTurnAlerts.entries, prefs.finishedTurns),
                    ).gated(),
                    title = "Finished turns",
                ),
            )
            // The wait only exists while alerts wait for the person to step away.
            if (prefs.onlyWhenAway) {
                add(
                    section(
                        choice(
                            SettingsControlIds.NOTIFICATIONS_GRACE,
                            "",
                            SettingsDesktopGrace.entries.map { it.label },
                            selected(SettingsDesktopGrace.entries, prefs.desktopGrace),
                        ).gated(),
                        title = "Wait before sending requests",
                    ),
                )
            }
        }
    }
    return page(SettingsRoute.NOTIFICATIONS, sections)
}

/**
 * Appearance page split into RN sections (RN SettingsAppearanceRouteScreen.tsx:16-29,
 * appearance/sections/ThemeAppearanceSection.tsx:333-396, TextAppearanceSection.tsx:22-43,
 * TerminalAppearanceSection.tsx:37-60, CodeAppearanceSection.tsx:31-64).
 */
internal fun appearance(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val prefs = snapshot.appearance
    val themeOptions = SettingsAppearanceModel.availableThemeOptions(snapshot.dynamicColorAvailable)
    val themeLabels = themeOptions.map { it.label }
    val terminalControls = buildList {
        add(toggle(SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM, "Custom font size", prefs.terminalCustomFont))
        if (prefs.terminalCustomFont) {
            val size = kotlin.math.round(prefs.terminalFontPt).toInt().coerceIn(
                SettingsAppearanceModel.TERMINAL_SIZE_RANGE.first,
                SettingsAppearanceModel.TERMINAL_SIZE_RANGE.last,
            )
            add(
                SettingsControl.Stepper(
                    SettingsControlIds.APPEARANCE_TERMINAL_SIZE,
                    "Font size",
                    size,
                    SettingsAppearanceModel.TERMINAL_SIZE_RANGE,
                ),
            )
        }
    }
    val codeControls = buildList {
        add(toggle(SettingsControlIds.APPEARANCE_CODE_CUSTOM, "Custom font size", prefs.codeCustomFont))
        if (prefs.codeCustomFont) {
            add(
                SettingsControl.Stepper(
                    SettingsControlIds.APPEARANCE_CODE_SIZE,
                    "Font size",
                    prefs.codeFontPt.coerceIn(
                        SettingsAppearanceModel.CODE_SIZE_RANGE.first,
                        SettingsAppearanceModel.CODE_SIZE_RANGE.last,
                    ),
                    SettingsAppearanceModel.CODE_SIZE_RANGE,
                ),
            )
        }
        add(toggle(SettingsControlIds.APPEARANCE_WORD_BREAK, "Word break", prefs.codeWordBreak))
    }
    val sections = buildList {
        add(
            section(
                choice(
                    SettingsControlIds.APPEARANCE_SCHEME,
                    "Color scheme",
                    SettingsColorScheme.entries.map { it.label },
                    selected(SettingsColorScheme.entries, prefs.colorScheme),
                ),
                choice(
                    SettingsControlIds.APPEARANCE_LIGHT_THEME,
                    "Themes (Light)",
                    themeLabels,
                    SettingsAppearanceModel.selectedThemeIndex(themeOptions, prefs.lightThemeId),
                ),
                choice(
                    SettingsControlIds.APPEARANCE_DARK_THEME,
                    "Themes (Dark)",
                    themeLabels,
                    SettingsAppearanceModel.selectedThemeIndex(themeOptions, prefs.darkThemeId),
                ),
                title = SettingsAppearanceModel.SECTION_THEME,
            ),
        )
        add(
            section(
                toggle(
                    SettingsControlIds.APPEARANCE_SYNC_COMPUTER,
                    "Sync computer theme",
                    prefs.syncComputerTheme,
                    "Use custom colors and layout set on your connected computer.",
                ),
                title = SettingsAppearanceModel.SECTION_COMPUTER_THEME,
            ),
        )
        if (prefs.hostThemeCustomized) {
            add(
                section(
                    SettingsControl.Action(
                        id = SettingsControlIds.APPEARANCE_AGENT_RESET,
                        label = SettingsAppearanceModel.AGENT_RESET_LABEL,
                        subtitle = SettingsAppearanceModel.AGENT_RESET_SUBTITLE,
                        effect = SettingsActionEffect.Mutate,
                    ),
                    title = SettingsAppearanceModel.SECTION_AGENT_THEME,
                ),
            )
        }
        add(
            section(
                SettingsControl.Stepper(
                    SettingsControlIds.APPEARANCE_TEXT_SIZE,
                    "Text size",
                    prefs.textSizePt.coerceIn(
                        SettingsAppearanceModel.TEXT_SIZE_RANGE.first,
                        SettingsAppearanceModel.TEXT_SIZE_RANGE.last,
                    ),
                    SettingsAppearanceModel.TEXT_SIZE_RANGE,
                ),
                toggle(SettingsControlIds.APPEARANCE_RENDER_MATH, "Render math", prefs.renderMath),
                title = SettingsAppearanceModel.SECTION_TEXT,
            ),
        )
        add(section(*terminalControls.toTypedArray(), title = SettingsAppearanceModel.SECTION_TERMINAL))
        add(section(*codeControls.toTypedArray(), title = SettingsAppearanceModel.SECTION_CODE_DIFFS))
        add(
            section(
                toggle(SettingsControlIds.APPEARANCE_HIGH_CONTRAST, "High contrast", prefs.highContrast, SettingsAppearanceModel.HIGH_CONTRAST_DETAIL),
                choice(
                    SettingsControlIds.APPEARANCE_DIFF_COLORS,
                    "Diff colors",
                    SettingsAppearanceModel.DIFF_COLOR_LABELS,
                    prefs.diffColors.ordinal,
                ),
                title = SettingsAppearanceModel.SECTION_ACCESSIBILITY,
            ),
        )
    }
    return page(SettingsRoute.APPEARANCE, sections)
}

internal fun keyboard(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val prefs = snapshot.keyboard
    val sections = buildList {
        add(
            section(
                SettingsControl.Choice(
                    id = SettingsControlIds.KEYBOARD_RETURN_KEY,
                    label = "Return key",
                    options = SettingsReturnKeyBehavior.entries.map { it.label },
                    selectedIndex = selected(SettingsReturnKeyBehavior.entries, prefs.returnKey),
                    optionDescriptions = SettingsReturnKeyBehavior.entries.map { it.description },
                ),
                title = "Return key",
                footer = "Applies to the composer when a hardware keyboard is connected.",
            ),
        )
        if (snapshot.environments.any { it.connected }) {
            add(
                section(
                    toggle(
                        SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS,
                        "Prompt suggestions",
                        prefs.promptSuggestions,
                        "After a reply, show a likely next prompt above the empty composer. Tap it to fill the composer; it is never sent for you.",
                    ),
                    title = "Composer",
                ),
            )
        }
    }
    return page(SettingsRoute.KEYBOARD, sections)
}


/**
 * Language page (RN `SettingsLanguageRouteScreen.tsx:18,43`).
 * Selection is a device preference overlaid from [SettingsAppLocaleStore] and intercepted in [SettingsSuiteViewModel.apply].
 */
internal fun language(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.LANGUAGE,
    listOf(section(
        choice(SettingsControlIds.LANGUAGE_LOCALE, "Language", SettingsLocale.entries.map { it.nativeName }, selected(SettingsLocale.entries, snapshot.locale)),
    )),
)

internal fun navigation(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.NAVIGATION_TABS,
    listOf(section(
*snapshot.hubInputs.registeredTabs.mapIndexed { index, tab -> info("nav.$index", tab, "") }.toTypedArray(),
title = "Tab order"
)),
)

/** Whether Live Voice (BYOK) (`PR #6862` parity) is available on Settings > Microphone. */
internal fun liveVoiceByokAvailable(snapshot: SettingsSuiteSnapshot): Boolean =
    snapshot.environments.any { it.connected }

/**
 * Microphone page (RN SettingsMicrophoneRouteScreen.tsx:109-133, VoiceEnvironmentSettings.tsx:123-368,
 * LiveVoiceSettingsSection.tsx). Interactive BYOK controls are rendered by [SettingsMicrophoneScreen].
 */
internal fun microphone(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi = SettingsPageUi()): SettingsPage {
    val selectedEnvId = ui.selectedVoiceEnvironmentId
    val envRows = snapshot.environments.map { env ->
        val voiceState = snapshot.voiceModelsByEnvironment[env.id]
        SettingsControl.Action(
            id = SettingsMicrophoneModel.envControlId(env.id),
            label = SettingsMicrophoneModel.manageLabel(env.label),
            subtitle = if (selectedEnvId == env.id) "Selected" else null,
            enabled = SettingsMicrophoneModel.canManageEnvironment(env, voiceState),
            effect = SettingsActionEffect.Mutate,
        )
    }

    val sections = buildList {
        if (!snapshot.microphoneAvailable) add(
            section(
                info("microphone.available", SettingsMicrophoneModel.UNAVAILABLE_LABEL, ""),
                title = SettingsMicrophoneModel.SECTION_VOICE_INPUT,
                footer = SettingsMicrophoneModel.UNAVAILABLE_FOOTER,
            ),
        )
        add(
            section(
                *envRows.toTypedArray(),
                title = SettingsMicrophoneModel.SECTION_ENV_MODELS,
                footer = SettingsMicrophoneModel.MANAGED_ON_COMPUTER.takeIf {
                    snapshot.environments.any { SettingsMicrophoneModel.isManagedOnComputer(it, snapshot.voiceModelsByEnvironment[it.id]) }
                },
            ),
        )
        if (selectedEnvId != null) {
            val voiceState = snapshot.voiceModelsByEnvironment[selectedEnvId]
            val errorMessage = ui.voiceErrorMessage ?: voiceState?.error
            if (voiceState?.canManage == false) {
                add(
                    section(
                        info("voice.permission", SettingsMicrophoneModel.PERMISSION_REQUIRED, ""),
                        title = SettingsMicrophoneModel.SECTION_VOICE_MODELS,
                    ),
                )
            } else {
                if (voiceState?.canReadFiles == true && voiceState.supportsModelLinking) {
                    add(
                        section(
                            SettingsControl.TextInput(
                                id = SettingsMicrophoneModel.linkControlId(selectedEnvId),
                                label = SettingsMicrophoneModel.SECTION_USE_EXISTING,
                                placeholder = SettingsMicrophoneModel.LINK_PLACEHOLDER,
                                value = ui.voiceLinkPath,
                                actionLabel = SettingsMicrophoneModel.USE_EXISTING_BUTTON,
                                enabled = !ui.voiceBusy,
                            ),
                            title = SettingsMicrophoneModel.SECTION_USE_EXISTING,
                        ),
                    )
                }
                val modelControls = buildList {
                    val sorted = SettingsMicrophoneModel.sortModels(voiceState?.models.orEmpty())
                    sorted.forEach { model ->
                        add(
                            SettingsControl.Action(
                                id = SettingsMicrophoneModel.modelControlId(selectedEnvId, model.id),
                                label = model.name,
                                subtitle = SettingsMicrophoneModel.modelSubtitle(model, voiceState?.acceleration),
                                enabled = !ui.voiceBusy && !(model.selected && model.installed),
                                effect = SettingsActionEffect.Mutate,
                            ),
                        )
                        if (model.installed) {
                            add(
                                SettingsControl.Action(
                                    id = SettingsMicrophoneModel.removeControlId(selectedEnvId, model.id),
                                    label = "Remove ${model.name}",
                                    destructive = true,
                                    enabled = !ui.voiceBusy,
                                    effect = SettingsActionEffect.Mutate,
                                ),
                            )
                        }
                    }
                    if (ui.voiceBusy) {
                        add(info("voice.busy", SettingsMicrophoneModel.UPDATING_LABEL, ""))
                    }
                    if (!errorMessage.isNullOrBlank()) {
                        add(info("voice.error", errorMessage, ""))
                    }
                }
                add(
                    section(
                        *modelControls.toTypedArray(),
                        title = SettingsMicrophoneModel.SECTION_VOICE_MODELS,
                    ),
                )
            }
        }
    }
    return page(SettingsRoute.MICROPHONE, sections)
}

internal fun localNotificationControls(prefs: SettingsNotificationPrefs, ui: SettingsPageUi): List<SettingsControl> {
    val copy = ui.notificationsCopy
    val botAlertsEnabled = SettingsNotificationsModel.botAlertsEnabled(prefs)
    return buildList {
        add(
            toggle(
                SettingsControlIds.NOTIFICATIONS_BOT_ALERTS,
                "Bot alerts on this device",
                botAlertsEnabled,
                "Show alerts from paired computers while GOAT is running.",
            ),
        )
        // R12-01 (RN GoatBotLocalNotificationsSettings.tsx): this device's preference.
        add(
            toggle(
                SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN,
                copy.hideLockScreenContent,
                ui.lockScreenPreview != NotificationPrivacyMode.FULL,
                copy.hideLockScreenContentDetail,
            ),
        )
        if (prefs.permission == SettingsNotificationPermission.NOT_ASKED) {
            add(
                SettingsControl.Action(
                    id = SettingsControlIds.NOTIFICATIONS_ALLOW,
                    label = SettingsNotificationsModel.ALLOW_LABEL,
                    subtitle = SettingsNotificationsModel.ALLOW_SUBTITLE,
                    effect = SettingsActionEffect.Mutate,
                ),
            )
        }
        if (prefs.permission == SettingsNotificationPermission.DISABLED) {
            add(
                SettingsControl.Action(
                    id = SettingsControlIds.NOTIFICATIONS_OPEN_SYSTEM,
                    label = SettingsNotificationsModel.OPEN_SYSTEM_LABEL,
                    subtitle = SettingsNotificationsModel.OPEN_SYSTEM_SUBTITLE,
                    effect = SettingsActionEffect.OpenSystemNotificationSettings,
                ),
            )
        }
        if (botAlertsEnabled) {
            add(
                SettingsControl.Action(
                    id = SettingsControlIds.NOTIFICATIONS_SEND_TEST,
                    label = SettingsNotificationsModel.SEND_TEST_LABEL,
                    subtitle = if (ui.testNotificationSent) SettingsNotificationsModel.TEST_SENT_SUBTITLE else null,
                    effect = SettingsActionEffect.Mutate,
                ),
            )
        }
    }
}
