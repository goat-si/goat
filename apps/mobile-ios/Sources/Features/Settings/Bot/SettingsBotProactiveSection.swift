import SwiftUI

struct SettingsBotProactiveHost: View {
    @State private var model: SettingsBotProactiveModel
    init(makeModel: () -> SettingsBotProactiveModel) { _model = State(initialValue: makeModel()) }
    var body: some View { SettingsBotProactiveSection(model: model) }
}

// RN: MobileProactiveBotSection.tsx:274-620.
struct SettingsBotProactiveSection: View {
    @Bindable var model: SettingsBotProactiveModel
    @State private var time = ""
    @State private var timezone = ""
    @State private var cooldown = ""
    @State private var slackIDs = ""
    @State private var discordIDs = ""
    @State private var token = ""
    @Environment(\.locale) private var locale
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    var body: some View {
        Group {
        if let snapshot = model.snapshot, snapshot.settingsLoaded {
            let settings = snapshot.settings
            let disabled = !snapshot.connected || !snapshot.canWrite || model.busy
            let inactive = disabled || !settings.enabled
            Section(GoatL10n.sourceText("Proactive Bot")) {
                toggle(GoatL10n.sourceText("Enable Proactive Bot"), description: GoatL10n.sourceText("Build incremental project memory and deliver private morning briefings or high-signal nudges."), value: settings.enabled, disabled: disabled) { $0.enabled = $1 }
                toggle(GoatL10n.sourceText("Morning briefing"), description: GoatL10n.sourceText("Deliver one daily summary on your schedule."), value: settings.morningBriefingEnabled, disabled: inactive) { $0.morningBriefingEnabled = $1 }
                toggle(GoatL10n.sourceText("Contextual nudges"), description: GoatL10n.sourceText("Surface urgent failures or channel mentions outside quiet hours."), value: settings.contextualNudgesEnabled, disabled: inactive) { $0.contextualNudgesEnabled = $1 }
                Button(GoatL10n.sourceText("Run briefing now")) { Task { await model.runNow() } }
                    .disabled(!snapshot.connected || !snapshot.canOperate || !settings.enabled || model.busy)
                if settings.paused || (settings.pausedUntilMS ?? 0) > Int64(Date().timeIntervalSince1970 * 1000) {
                    Button(GoatL10n.sourceText("Resume Proactive Bot")) { Task { await model.update { $0.paused = false; $0.pausedUntilMS = nil } } }
                        .disabled(disabled)
                } else {
                    Button(SettingsBotProactiveL10n.pauseOneHour(copyLocale)) { Task { await model.update {
                        $0.paused = false; $0.pausedUntilMS = Int64(Date().timeIntervalSince1970 * 1000) + 3_600_000
                    } } }.disabled(inactive)
                    Button(GoatL10n.sourceText("Pause for 4 hours")) { Task { await model.update {
                        $0.paused = false; $0.pausedUntilMS = Int64(Date().timeIntervalSince1970 * 1000) + 14_400_000
                    } } }.disabled(inactive)
                    Button(GoatL10n.sourceText("Pause until resumed")) { Task { await model.update { $0.paused = true; $0.pausedUntilMS = nil } } }
                        .disabled(inactive)
                }
                if let feedback = model.feedback { Text(feedback) }
            }
            Section(GoatL10n.sourceText("Proactivity level")) {
                ForEach(["off", "briefings_only", "balanced", "proactive"], id: \.self) { level in
                    Button { Task { await model.update { $0.proactivityLevel = level } } } label: {
                        HStack {
                            VStack(alignment: .leading) { Text(levelLabel(level)); Text(levelDescription(level)).font(.footnote) }
                            Spacer(); if settings.proactivityLevel == level { Image(systemName: "checkmark") }
                        }
                    }.disabled(inactive)
                }
            }
            Section(GoatL10n.sourceText("Morning schedule")) {
                HStack {
                    TextField(GoatL10n.sourceText("Morning briefing time"), text: $time).disabled(inactive)
                    Button(GoatBotHomeL10n.save(locale: copyLocale)) { Task { await model.saveTime(time) } }.disabled(inactive)
                }
                // A tap in the field must not run Save (pass-10 P10T2-10).
                .buttonStyle(.settingsRowAction)
                SettingsBotBriefingDaysRow(days: settings.morningBriefingWeekdays) { day in
                    Task { await model.update { $0.morningBriefingWeekdays = SettingsBotBriefingDays.toggling(day, in: $0.morningBriefingWeekdays) } }
                }.disabled(inactive)
                HStack {
                    Text(SettingsBotProactiveL10n.timezone(copyLocale))
                    TextField(SettingsBotProactiveL10n.timezonePlaceholder(copyLocale), text: $timezone)
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        #endif
                        .disabled(inactive)
                    Button(GoatBotHomeL10n.save(locale: copyLocale)) { Task { await model.update { $0.timezone = timezone.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : timezone.trimmingCharacters(in: .whitespacesAndNewlines) } } }
                        .disabled(inactive)
                }.buttonStyle(.settingsRowAction)
            }
            Section(SettingsBotProactiveL10n.nudges(copyLocale)) {
                HStack {
                    Text(SettingsBotProactiveL10n.cooldown(copyLocale))
                    TextField("30", text: $cooldown)
                        #if os(iOS)
                        .keyboardType(.numberPad)
                        #endif
                        .disabled(inactive)
                    Button(GoatBotHomeL10n.save(locale: copyLocale)) {
                        let value = min(1440, max(5, Int(cooldown) ?? 30))
                        cooldown = String(value)
                        Task { await model.update { $0.nudgeCooldownMinutes = value } }
                    }.disabled(inactive)
                }.buttonStyle(.settingsRowAction)
            }
            Section(SettingsBotProactiveL10n.workMachine(copyLocale)) {
                if snapshot.supportsWorkMachines {
                    Picker(SettingsBotProactiveL10n.workMachine(copyLocale), selection: Binding(
                        get: { snapshot.workMachineID ?? "" },
                        set: { value in Task { await model.setWorkMachine(value.isEmpty ? nil : value) } }
                    )) {
                        Text(SettingsBotProactiveL10n.automatic(copyLocale)).tag("")
                        ForEach(snapshot.workMachines) { machine in
                            Text(machine.label).tag(machine.id)
                        }
                        // A computer that left the fleet stays readable; the picker would show nothing for it.
                        if let gone = snapshot.removedWorkMachineID {
                            Text(SettingsBotProactiveL10n.removedMachine(gone, copyLocale)).tag(gone).selectionDisabled()
                        }
                    }.disabled(disabled)
                } else {
                    Text(SettingsBotProactiveL10n.workMachineUnsupported(copyLocale)).font(.footnote)
                }
            }
            Section(GoatL10n.sourceText("Proactive sources")) {
                toggle(GoatL10n.sourceText("Threads"), description: GoatL10n.sourceText("Include thread completions, blockers, and pending requests."), value: settings.sources.threadsEnabled, disabled: inactive) { $0.sources.threadsEnabled = $1 }
                toggle("GitHub", description: GoatL10n.sourceText("Include pull requests, CI checks, and reviews."), value: settings.sources.githubEnabled, disabled: inactive) { $0.sources.githubEnabled = $1 }
                toggle(GoatL10n.sourceText("Slack passive sweep"), description: GoatL10n.sourceText("Read opted-in Slack channels privately. Never auto-replies."), value: settings.sources.slackEnabled, disabled: inactive) { $0.sources.slackEnabled = $1 }
                HStack {
                    TextField(GoatL10n.sourceText("Slack channel IDs"), text: $slackIDs).disabled(inactive)
                    Button(GoatBotHomeL10n.save(locale: copyLocale)) { Task { await model.update { $0.sources.slackChannelIDs = parseIDs(slackIDs) } } }.disabled(inactive)
                }
                .buttonStyle(.settingsRowAction)
                toggle(GoatL10n.sourceText("Discord passive sweep"), description: GoatL10n.sourceText("Read opted-in Discord channels privately. Never auto-replies."), value: settings.sources.discordEnabled, disabled: inactive) { $0.sources.discordEnabled = $1 }
                HStack {
                    TextField(GoatL10n.sourceText("Discord channel IDs"), text: $discordIDs).disabled(inactive)
                    Button(GoatBotHomeL10n.save(locale: copyLocale)) { Task { await model.update { $0.sources.discordChannelIDs = parseIDs(discordIDs) } } }.disabled(inactive)
                }
                .buttonStyle(.settingsRowAction)
                Text(GoatL10n.sourceText("Discord passive bot token (write-only) · \(snapshot.discordTokenConfigured ? GoatL10n.sourceText("Configured") : GoatL10n.sourceText("Not configured"))"))
                SecureField(GoatL10n.sourceText("Discord passive bot token"), text: $token).disabled(disabled)
                HStack {
                    Button(GoatL10n.sourceText("Save token")) {
                        let value = token.trimmingCharacters(in: .whitespacesAndNewlines)
                        Task { if await model.setToken(value) { token = "" } }
                    }.disabled(disabled || token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    Button(GoatL10n.sourceText("Clear")) { Task { if await model.setToken(nil) { token = "" } } }
                        .disabled(disabled || !snapshot.discordTokenConfigured)
                }
                // Save token and Clear share one row: Clear must not also save (pass-10 P10T2-10).
                .buttonStyle(.settingsRowAction)
            }
            let muted = settings.mutedProjects.map { ("threads", $0) } + settings.mutedRepos.map { ("github", $0) }
                + settings.mutedChannels.map { ($0.hasPrefix("discord:") ? "discord" : "slack", $0) }
            if !muted.isEmpty {
                Section(GoatL10n.sourceText("Muted proactive sources")) {
                    ForEach(Array(muted.enumerated()), id: \.offset) { entry in
                        Button(GoatL10n.sourceText("\(entry.element.1) · Unmute")) { Task { await model.unmuteSource(kind: entry.element.0, sourceID: entry.element.1) } }
                            .disabled(!snapshot.connected || !snapshot.canOperate || model.busy)
                    }
                }
            }
            Section(GoatL10n.sourceText("Proactive activity log")) {
                Button(SettingsBotProactiveL10n.refresh(copyLocale)) { Task { await model.refresh() } }.disabled(!snapshot.connected || model.busy)
                if snapshot.audit.isEmpty { Text(GoatL10n.sourceText("No recent proactive runs recorded yet.")) }
                ForEach(Array(snapshot.audit.prefix(5))) { entry in
                    VStack(alignment: .leading) { Text(outcome(entry.outcome)); Text("\(entry.tokenCost) tok · \(entry.detail)").font(.footnote) }
                }
            }
            if !snapshot.connected { Text(GoatL10n.sourceText("Connect \(snapshot.computer) to change Proactive Bot settings.")) }
            else if !snapshot.canWrite { Text(GoatL10n.sourceText("This device does not have permission to change Proactive Bot settings.")) }
            if let error = model.error { Text(error) }
        } else if let snapshot = model.snapshot {
            Section {
                if snapshot.connected { Text(GoatL10n.sourceText("Couldn't load Proactive Bot settings. Try again.")) }
                else { Text(GoatL10n.sourceText("Connect \(snapshot.computer) to change Proactive Bot settings.")) }
                Button(GoatL10n.sourceText("Try again")) { Task { await load() } }
            }
        } else if let error = model.error {
            Section { Text(error); Button(GoatL10n.sourceText("Try again")) { Task { await load() } } }
        } else {
            Section { ProgressView() }
        }
        }
        .task { await load() }
        .onChange(of: model.snapshot?.settings) { old, settings in
            if let settings { hydrate(settings, unlike: old) }
        }
        .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in
            Task { await model.followLiveSettings() }
        }
    }
    private func load() async {
        await model.refresh()
        if let settings = model.snapshot?.settings { hydrate(settings) }
    }
    /// Fills the fields whose saved value changed, so a change made elsewhere leaves words being typed in the others.
    private func hydrate(_ settings: SettingsBotProactiveSettings, unlike old: SettingsBotProactiveSettings? = nil) {
        if old?.morningBriefingTime != settings.morningBriefingTime { time = settings.morningBriefingTime }
        if old == nil || old?.timezone != settings.timezone { timezone = settings.timezone ?? "" }
        if old?.nudgeCooldownMinutes != settings.nudgeCooldownMinutes { cooldown = String(settings.nudgeCooldownMinutes) }
        if old?.sources.slackChannelIDs != settings.sources.slackChannelIDs { slackIDs = settings.sources.slackChannelIDs.joined(separator: ", ") }
        if old?.sources.discordChannelIDs != settings.sources.discordChannelIDs { discordIDs = settings.sources.discordChannelIDs.joined(separator: ", ") }
    }
    private func toggle(_ title: String, description: String, value: Bool, disabled: Bool,
                        change: @escaping (inout SettingsBotProactiveSettings, Bool) -> Void) -> some View {
        Toggle(isOn: Binding(get: { value }, set: { value in Task { await model.update { change(&$0, value) } } })) {
            VStack(alignment: .leading) { Text(title); Text(description).font(.footnote) }
        }
            .disabled(disabled)
    }
    private func parseIDs(_ text: String) -> [String] {
        var seen = Set<String>()
        return text.split(whereSeparator: { $0 == "," || $0.isWhitespace }).map(String.init).filter { seen.insert($0).inserted }
    }
    private func levelLabel(_ level: String) -> String {
        switch level { case "off": GoatL10n.sourceText("Off"); case "briefings_only": GoatL10n.sourceText("Briefings only"); case "balanced": GoatL10n.sourceText("Balanced"); default: GoatL10n.sourceText("Proactive") }
    }
    private func levelDescription(_ level: String) -> String {
        switch level {
        case "off": GoatL10n.sourceText("Pause all briefings and nudges.")
        case "briefings_only": GoatL10n.sourceText("Scheduled morning briefings without interrupting nudges.")
        case "balanced": GoatL10n.sourceText("Morning briefings plus high-signal contextual nudges.")
        default: GoatL10n.sourceText("More frequent nudges across opted-in sources.")
        }
    }
    private func outcome(_ value: String) -> String {
        switch value {
        case "surfaced": GoatL10n.sourceText("Briefing delivered"); case "nothing_to_do": GoatL10n.sourceText("No new activity"); case "deferred_quiet_hours": GoatL10n.sourceText("Deferred for quiet hours")
        case "paused": GoatL10n.sourceText("Paused"); case "budget_paused": GoatL10n.sourceText("Daily budget reached"); case "missed_beyond_grace": GoatL10n.sourceText("Missed schedule window")
        case "pool_not_primary": GoatL10n.sourceText("Standby host skipped"); case "conflict_skipped": GoatL10n.sourceText("Skipped on conflict"); case "error": GoatL10n.sourceText("Run failed")
        default: value
        }
    }
}
