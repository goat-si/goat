import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Behaviour of the local Settings pages (RN settings routes for appearance, language, keyboard,
/// microphone, project grouping, thread behavior and follow-ups).
@MainActor
@Suite("Settings interface pages")
struct SettingsInterfacePagesTests {
    private func preferences(_ json: String? = nil) -> (SettingsPreferences, MemoryPreferenceStorage) {
        let storage = MemoryPreferenceStorage(data: json.map { Data($0.utf8) })
        return (SettingsPreferences(storage: storage), storage)
    }

    private func storedObject(_ storage: MemoryPreferenceStorage) throws -> [String: Any] {
        let data = try #require(storage.data)
        return try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    private func points(_ value: Double, digits: Int) -> String {
        let formatter = NumberFormatter()
        formatter.minimumFractionDigits = digits
        formatter.maximumFractionDigits = digits
        let number = formatter.string(from: NSNumber(value: value)) ?? ""
        return number + " pt"
    }

    @Test func appearanceFieldsResolveToRNDefaults() {
        let (prefs, _) = preferences()
        let document = prefs.document
        #expect(document.resolvedThemeMode == .system)
        #expect(document.resolvedLightThemeID == .stock)
        #expect(document.resolvedDarkThemeID == .stock)
        #expect(document.resolvedSyncHostTheme)
        #expect(document.resolvedBaseFontSize == 16)
        #expect(!document.isTerminalFontSizeCustom)
        #expect(document.resolvedTerminalFontSize == 10.5)
        #expect(!document.isCodeFontSizeCustom)
        #expect(document.resolvedCodeFontSize == 12)
        #expect(!document.resolvedCodeWordBreak)
        #expect(document.resolvedMathRenderingEnabled)
        #expect(document.resolvedToolCallVisibility == .showAll)
        #expect(document.resolvedMicrophones.map { $0.kind } == [.wired, .bluetooth, .builtIn, .carPlay])
        #expect(document.resolvedMicrophones.allSatisfy { !$0.isDevice })
    }

    @Test func appearanceWritesUseRNKeysAndKeepUnknownKeys() throws {
        let (prefs, storage) = preferences(#"{"threadListSort":"recent","markdownFontSize":18}"#)
        #expect(prefs.document.resolvedBaseFontSize == 18)
        prefs.update {
            $0.themeMode = .dark
            $0.themeId = "grove"
            $0.lightThemeId = "grove"
            $0.darkThemeId = "ocean"
            $0.syncHostTheme = false
            $0.baseFontSize = 18
            $0.terminalFontSize = 12
            $0.codeFontSize = 14
            $0.codeWordBreak = true
            $0.mathRenderingEnabled = false
            $0.toolCallVisibility = .zen
            $0.microphones = [SettingsMicrophoneEntry(kind: .bluetooth, uid: "air", name: "AirPods")]
            $0.projectGroupingEnabled = false
        }
        let object = try storedObject(storage)
        #expect(object["themeMode"] as? String == "dark")
        #expect(object["themeId"] as? String == "grove")
        #expect(object["lightThemeId"] as? String == "grove")
        #expect(object["darkThemeId"] as? String == "ocean")
        #expect(object["syncHostTheme"] as? Bool == false)
        #expect(object["baseFontSize"] as? Int == 18)
        #expect(object["terminalFontSize"] as? Double == 12)
        #expect(object["codeFontSize"] as? Int == 14)
        #expect(object["codeWordBreak"] as? Bool == true)
        #expect(object["mathRenderingEnabled"] as? Bool == false)
        #expect(object["toolCallVisibility"] as? String == "zen")
        #expect(object["projectGroupingEnabled"] as? Bool == false)
        #expect(object["threadListSort"] as? String == "recent")
        #expect(object["markdownFontSize"] as? Int == 18)
        let saved = object["microphones"] as? [[String: Any]]
        #expect(saved?.first?["kind"] as? String == "bluetooth")
        #expect(saved?.first?["uid"] as? String == "air")
        #expect(saved?.first?["name"] as? String == "AirPods")
        let reopened = SettingsPreferences(storage: storage).document
        #expect(reopened.resolvedBaseFontSize == 18)
        #expect(reopened.isTerminalFontSizeCustom)
        #expect(reopened.resolvedToolCallVisibility == .zen)
        #expect(reopened.resolvedMicrophones.contains { $0.uid == "air" && $0.name == "AirPods" })
    }

    @Test func clearingACustomFontSizeRemovesItsKey() throws {
        let (prefs, storage) = preferences()
        prefs.update { $0.terminalFontSize = 11 }
        prefs.update { $0.terminalFontSize = nil }
        let object = try storedObject(storage)
        #expect(object["terminalFontSize"] == nil)
        #expect(!prefs.document.isTerminalFontSizeCustom)
    }

    @Test func legacyGroupingBooleanStillResolvesWhenTheModeIsAbsent() {
        let (prefs, _) = preferences(#"{"projectGroupingEnabled":false}"#)
        #expect(prefs.document.resolvedProjectGroupingMode == .separate)
    }

    @Test func themeCardSelectionWritesBothAppearancesAndTheActiveTheme() throws {
        let (prefs, storage) = preferences()
        let model = SettingsAppearancePageModel(preferences: prefs)
        model.selectTheme(.grove, appearance: .light, active: .dark)
        var object = try storedObject(storage)
        #expect(object["lightThemeId"] as? String == "grove")
        #expect(object["darkThemeId"] as? String == "goat-code")
        #expect(object["themeId"] as? String == "goat-code")
        model.selectBoth(.ocean)
        object = try storedObject(storage)
        #expect(object["lightThemeId"] as? String == "ocean")
        #expect(object["darkThemeId"] as? String == "ocean")
        #expect(object["themeId"] as? String == "ocean")
        #expect(model.lightThemeID == .ocean)
        #expect(model.darkThemeID == .ocean)
    }

    @Test func appearanceControlsPersistAndClamp() {
        let (prefs, _) = preferences()
        var opened: [SettingsRouteRequest] = []
        let model = SettingsAppearancePageModel(preferences: prefs) { opened.append($0) }
        #expect(model.themeMode == .system)
        #expect(model.baseFontSizeLabel == points(16, digits: 0))
        #expect(!model.terminalFontSizeCustom)
        #expect(!model.codeFontSizeCustom)
        #expect(model.mathRenderingEnabled)
        #expect(model.syncHostTheme)
        #expect(!model.showsAgentThemeReset)
        model.setThemeMode(.light)
        model.setBaseFontSize(30)
        model.setMathRenderingEnabled(false)
        model.setSyncHostTheme(false)
        model.setCodeWordBreak(true)
        model.setTerminalFontCustom(true)
        #expect(model.baseFontSize == 22)
        #expect(prefs.document.baseFontSize == 22)
        #expect(!model.mathRenderingEnabled)
        #expect(!model.syncHostTheme)
        #expect(model.codeWordBreak)
        #expect(model.terminalFontSizeCustom)
        #expect(model.terminalFontSize == 14)
        #expect(model.terminalFontSizeLabel == points(14, digits: 1))
        model.setBaseFontSize(20)
        model.setTerminalFontCustom(false)
        model.setTerminalFontCustom(true)
        #expect(model.terminalFontSize == 13)
        model.setCodeFontCustom(true)
        #expect(model.codeFontSize == 15)
        model.setCodeFontSize(4)
        #expect(model.codeFontSize == 8)
        model.setBaseFontSize(3)
        #expect(model.baseFontSize == 11)
        #expect(opened.isEmpty)
        #expect(model.themeOptions.map { $0.label } == ["GOAT", "GOAT Chat", "Grove", "Ocean", "Ember", "Iris"])
    }

    @Test func agentThemeResetShowsOnlyForACustomHostAppearance() async {
        let (prefs, _) = preferences()
        let plain = SettingsAppearancePageModel(
            preferences: prefs,
            hostAppearance: SettingsHostAppearance(themeID: "grove", environmentThemeID: "ocean", hasLayout: false)
        )
        #expect(!plain.showsAgentThemeReset)
        let reset = RecordingHostAppearance()
        let custom = SettingsAppearancePageModel(
            preferences: prefs,
            hostAppearance: SettingsHostAppearance(themeID: "grove", environmentThemeID: "grove", hasLayout: false),
            hostAppearanceServing: reset
        )
        #expect(custom.showsAgentThemeReset)
        await custom.resetAgentTheme()
        #expect(reset.resets == 1)
        #expect(!custom.showsAgentThemeReset)
    }

    @Test func languageCheckmarkFollowsTheResolvedLanguageAndHasNoFooter() throws {
        let (prefs, storage) = preferences()
        var opened: [SettingsRouteRequest] = []
        let model = SettingsLanguagePageModel(preferences: prefs) { opened.append($0) }
        #expect(model.footer == nil)
        #expect(model.choices.first?.id == "system")
        #expect(model.choices.first?.label == "System default")
        #expect(model.choices.first?.isSelected == true)
        #expect(model.choices.first { $0.id == "en" }?.isSelected == false)
        #expect(model.choices.map { $0.label } == [
            "System default", "English", "Español", "中文（简体）", "Português (Brasil)", "Français", "Deutsch", "日本語", "한국어", "Русский",
        ])
        model.select("system")
        #expect(model.choices.first?.isSelected == true)
        #expect(model.choices.first { $0.id == "en" }?.isSelected == false)
        model.select("ko")
        #expect(model.choices.first { $0.id == "ko" }?.isSelected == true)
        let object = try storedObject(storage)
        #expect(object["language"] as? String == "ko")
        #expect(opened.isEmpty)
    }

    @Test func keyboardSavesTheReturnKeyAndHidesPromptSuggestionsUntilAHostAnswers() {
        let (prefs, _) = preferences()
        var opened: [SettingsRouteRequest] = []
        let model = SettingsKeyboardPageModel(preferences: prefs) { opened.append($0) }
        #expect(model.footer == "Applies to the composer when a hardware keyboard is connected.")
        #expect(!model.showsPromptSuggestions)
        #expect(model.choices.map { $0.label } == ["Send message", "Insert new line"])
        #expect(model.choices.map { $0.detail } == [
            "Return sends the message. Shift-Return inserts a new line.",
            "Return inserts a new line. Command-Return sends the message.",
        ])
        #expect(model.choices.first?.isSelected == true)
        model.select("newline")
        #expect(prefs.document.composerEnterBehavior == .newline)
        #expect(model.choices.first { $0.id == "newline" }?.isSelected == true)
        #expect(opened.isEmpty)
    }

    @Test func promptSuggestionsAppearWhenTheHostHasAnswered() async {
        let (prefs, _) = preferences()
        let host = RecordingPromptSuggestions(state: SettingsPromptSuggestionsState(enabled: true, canWrite: true, error: nil))
        let model = SettingsKeyboardPageModel(preferences: prefs, promptSuggestions: host.state, promptSuggestionsServing: host)
        #expect(model.showsPromptSuggestions)
        #expect(model.promptSuggestions?.enabled == true)
        await model.setPromptSuggestions(false)
        #expect(host.writes == [false])
        #expect(model.promptSuggestions?.enabled == false)
        #expect(model.promptSuggestions?.error == nil)
    }

    @Test func projectGroupingSavesOnTapWithTheLegacyBoolean() throws {
        let (prefs, storage) = preferences()
        let model = SettingsProjectGroupingPageModel(preferences: prefs)
        #expect(model.footer == nil)
        #expect(model.choices.map { $0.label } == ["Group by repository", "Group by repository path", "Keep separate"])
        #expect(model.choices.map { $0.detail } == [
            "Matching repositories appear as one project.",
            "Keep monorepo paths separate.",
            "Show every workspace as its own project.",
        ])
        #expect(model.choices.first?.isSelected == true)
        model.select("repository_path")
        let object = try storedObject(storage)
        #expect(object["projectGroupingMode"] as? String == "repository_path")
        #expect(object["projectGroupingEnabled"] as? Bool == true)
        model.select("separate")
        let separate = try storedObject(storage)
        #expect(separate["projectGroupingEnabled"] as? Bool == false)
        #expect(prefs.document.projectGroupingMode == .separate)
    }

    @Test func followUpsDefaultToSteerAndUseTheIOSFooter() throws {
        let (prefs, storage) = preferences()
        let model = SettingsFollowUpsPageModel(preferences: prefs)
        #expect(model.sectionTitle == "While the agent is running")
        #expect(model.footer == "Long-press the send button to use the other option for a single message. With a hardware keyboard, hold Command while sending.")
        #expect(model.choices.map { $0.label } == ["Queue", "Steer"])
        #expect(model.choices.first { $0.id == "steer" }?.isSelected == true)
        #expect(model.choices.map { $0.detail } == [
            "Your message waits and runs after the current turn finishes.",
            "Your message reaches the agent right away, changing what it is working on.",
        ])
        model.select("queue")
        let object = try storedObject(storage)
        #expect(object["followUpBehavior"] as? String == "queue")
    }

    @Test func threadBehaviorPersistsDeviceTogglesAndHidesHostSections() {
        let (prefs, _) = preferences()
        let model = SettingsThreadBehaviorPageModel(preferences: prefs)
        #expect(model.useLastProject)
        #expect(!model.showGoatBotThreads)
        #expect(model.goatBotSubtitle == "List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device.")
        #expect(model.workingSection)
        #expect(model.workingFooter == "Order active threads by when each last came back to you. Running work stays in Priority at the top of the list. While this is on, active threads cannot be moved.")
        #expect(model.toolCallChoices.first { $0.id == "showAll" }?.isSelected == true)
        #expect(model.toolCallChoices.map { $0.label } == ["Show all", "Hide successful", "Hide all", "Zen"])
        #expect(model.toolCallFooter == "Hide the commands, edits, and searches agents run, so a thread reads like a conversation. Hide successful keeps calls that fail. Zen also hides the agent's in-between messages and shows only final answers. Approvals, questions, and errors always show.")
        #expect(!model.showsUsageLimits)
        #expect(!model.showsAutoSettle)
        #expect(!model.showsAcrossEnvironments)
        #expect(!model.showsPlanModeNote)
        model.useLastProject = false
        model.showGoatBotThreads = true
        model.workingSection = false
        model.selectToolCall("hideSuccessful")
        #expect(prefs.document.useLastProjectForNewThreads == false)
        #expect(prefs.document.showGoatBotThreads == true)
        #expect(prefs.document.workingShelfEnabled == false)
        #expect(prefs.document.toolCallVisibility == .hideSuccessful)
    }

    @Test func threadHostSectionsFollowTheSnapshotAndProjectScopeHidesUsageLimits() async {
        let (prefs, _) = preferences()
        let host = RecordingThreadHost(snapshot: SettingsThreadHostSnapshot(
            autoResumeLimitedThreads: false,
            snoozeLimitedThreads: true,
            autoSettleOnMerge: true,
            inactiveDays: nil,
            mismatchLabels: ["Studio"]
        ))
        let model = SettingsThreadBehaviorPageModel(preferences: prefs, hostSettings: host)
        await model.loadHostSettings()
        #expect(model.showsUsageLimits)
        #expect(model.showsAutoSettle)
        #expect(model.showsAcrossEnvironments)
        #expect(model.mismatchSummary == "Studio")
        model.projectSelected = true
        #expect(!model.showsUsageLimits)
        #expect(model.showsAutoSettle)
        await model.setInactiveThreads(true)
        #expect(model.inactiveDays == 7)
        #expect(model.inactiveDaysLabel == "7 days")
        await model.applyAutoSettleDefaults()
        #expect(host.applied == 1)
    }

    @Test func microphoneOrderCopyPermissionAndForgetMatchRN() {
        let (prefs, _) = preferences()
        var settingsOpens = 0
        var routes: [SettingsRouteRequest] = []
        let granted = SettingsMicrophonePageModel(preferences: prefs, permission: .granted, onOpen: { routes.append($0) })
        #expect(granted.permissionActionLabel == nil)
        #expect(granted.rows.map { $0.title } == ["Other wired", "Other Bluetooth", "Built-in microphone", "CarPlay"])
        #expect(granted.rows.map { $0.subtitle } == [
            "Headsets and USB microphones not listed",
            "AirPods, headsets, and cars not listed",
            "The microphone on this device",
            "The car’s microphone",
        ])
        #expect(granted.rows.map { $0.symbol } == ["cable.connector", "headphones", "iphone", "car"])
        #expect(!granted.showsEditControl)
        #expect(granted.preferredOrderFooter == "Voice input records from the first connected microphone in this list. Wired and Bluetooth devices are added by name after you use voice input with them connected; until then, the Other row ranks them.")
        #expect(granted.voiceSectionTitle == "Voice transcription")
        #expect(granted.voiceInputLabel == "Use existing voice input")
        #expect(granted.voiceInputDetail == "Selected")
        #expect(granted.voiceEnvironmentLabels.isEmpty)

        let ask = SettingsMicrophonePageModel(preferences: prefs, permission: .ask)
        #expect(ask.permissionSectionTitle == "Microphone access")
        #expect(ask.permissionActionLabel == "Allow microphone access")
        #expect(ask.permissionFooter == "Voice input needs microphone access before it can record or list your microphones.")

        let denied = SettingsMicrophonePageModel(
            preferences: prefs,
            permission: .denied,
            onOpenSystemSettings: { settingsOpens += 1 }
        )
        #expect(denied.permissionActionLabel == "Open Settings")
        #expect(denied.permissionFooter == "Microphone access is off for GOAT. Turn it on in Settings to use voice input.")
        denied.openSystemSettings()
        #expect(settingsOpens == 1)
        #expect(routes.isEmpty)

        prefs.update { $0.microphones = [SettingsMicrophoneEntry(kind: .bluetooth, uid: "air", name: "AirPods")] }
        let editing = SettingsMicrophonePageModel(preferences: prefs, permission: .granted)
        #expect(editing.showsEditControl)
        #expect(editing.rows.map { $0.title } == ["AirPods", "Other Bluetooth", "Other wired", "Built-in microphone", "CarPlay"])
        #expect(editing.rows[0].canForget)
        #expect(!editing.rows[1].canForget)
        #expect(editing.rows[0].accessibilityLabel == "AirPods, Bluetooth, 1 of 5")
        editing.toggleEditing()
        #expect(editing.isEditing)
        editing.forget("air")
        #expect(!editing.rows.contains { $0.title == "AirPods" })
        #expect(prefs.document.microphones?.contains { $0.uid == "air" } == false)
        let before = editing.rows.map { $0.title }
        editing.move(from: IndexSet(integer: 3), toOffset: 0)
        #expect(editing.rows.first?.title == "CarPlay")
        #expect(editing.rows.map { $0.title } != before)
        let reopened = SettingsMicrophonePageModel(preferences: prefs, permission: .granted)
        #expect(reopened.rows.map { $0.title } == editing.rows.map { $0.title })
    }
}

@MainActor
private final class RecordingHostAppearance: SettingsHostAppearanceServing {
    var resets = 0
    func current() async -> SettingsHostAppearance? {
        SettingsHostAppearance(themeID: "goat-code", environmentThemeID: nil, hasLayout: false)
    }
    func resetToDefault() async { resets += 1 }
}

@MainActor
private final class RecordingPromptSuggestions: SettingsPromptSuggestionsServing {
    var state: SettingsPromptSuggestionsState
    var writes: [Bool] = []
    init(state: SettingsPromptSuggestionsState) { self.state = state }
    func load() async -> SettingsPromptSuggestionsState? { state }
    func setEnabled(_ enabled: Bool) async -> SettingsPromptSuggestionsState {
        writes.append(enabled)
        state.enabled = enabled
        state.error = nil
        return state
    }
}

@MainActor
private final class RecordingThreadHost: SettingsThreadHostSettingsServing {
    var snapshot: SettingsThreadHostSnapshot
    var applied = 0
    var updates: [SettingsThreadHostSnapshot] = []
    init(snapshot: SettingsThreadHostSnapshot) { self.snapshot = snapshot }
    func load() async -> SettingsThreadHostSnapshot? { snapshot }
    func update(_ snapshot: SettingsThreadHostSnapshot) async {
        updates.append(snapshot)
        self.snapshot = snapshot
    }
    func applyAutoSettleDefaults() async { applied += 1 }
}
