import Foundation
import Observation

public struct SettingsVoiceEnvironmentOption: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public init(id: String, label: String) {
        self.id = id
        self.label = label
    }
}

@Observable
@MainActor
public final class SettingsMicrophonePageModel {
    private let preferences: SettingsPreferences
    private let onOpen: (SettingsRouteRequest) -> Void
    private let onOpenSystemSettings: () -> Void
    private let permissionSource: (any SettingsMicrophonePermissionReading)?
    public private(set) var permission: SettingsMicrophonePermission
    public var isEditing = false
    public let preferredOrderFooter = "Voice input records from the first connected microphone in this list. Wired and Bluetooth devices are added by name after you use voice input with them connected; until then, the Other row ranks them."
    public let voiceSectionTitle = "Voice transcription"
    public let voiceInputLabel = "Use existing voice input"
    public let voiceEnvironments: [SettingsVoiceEnvironmentOption]
    public let liveVoiceByok: SettingsLiveVoiceByokModel?

    public var selectedVoiceEnvironmentID: String? {
        preferences.document.voiceTranscriptionEnvironmentId
    }

    public var voiceInputDetail: String? {
        selectedVoiceEnvironmentID == nil ? "Selected" : nil
    }

    public var voiceEnvironmentLabels: [String] {
        voiceEnvironments.map(\.label)
    }

    public var voiceSectionFooter: String? {
        voiceEnvironments.isEmpty
            ? nil
            : "Choose a connected computer to transcribe voice recordings remotely, or use this device's built-in voice input."
    }

    public func selectVoiceEnvironment(_ id: String?) {
        preferences.update { $0.voiceTranscriptionEnvironmentId = id }
    }

    public init(
        preferences: SettingsPreferences,
        permission: SettingsMicrophonePermission = .checking,
        permissionSource: (any SettingsMicrophonePermissionReading)? = nil,
        voiceEnvironments: [SettingsVoiceEnvironmentOption] = [],
        liveVoiceByok: SettingsLiveVoiceByokModel? = nil,
        onOpenSystemSettings: @escaping () -> Void = {},
        onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.preferences = preferences
        self.permission = permission
        self.permissionSource = permissionSource
        self.voiceEnvironments = voiceEnvironments
        self.liveVoiceByok = liveVoiceByok
        self.onOpenSystemSettings = onOpenSystemSettings
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }
    public func openSystemSettings() { onOpenSystemSettings() }

    public var permissionSectionTitle: String? {
        switch permission {
        case .ask, .denied: "Microphone access"
        case .checking, .granted: nil
        }
    }
    public var permissionActionLabel: String? {
        switch permission {
        case .ask: "Allow microphone access"
        case .denied: "Open Settings"
        case .checking, .granted: nil
        }
    }
    public var permissionFooter: String? {
        switch permission {
        case .ask: "Voice input needs microphone access before it can record or list your microphones."
        case .denied: "Microphone access is off for GOAT. Turn it on in Settings to use voice input."
        case .checking, .granted: nil
        }
    }

    public var rows: [SettingsMicrophoneRowState] {
        let entries = preferences.document.resolvedMicrophones
        return entries.enumerated().map { index, entry in
            SettingsMicrophoneCopy.row(entry, position: index + 1, count: entries.count)
        }
    }
    public var showsEditControl: Bool { rows.contains { $0.canForget } }
    public func toggleEditing() { isEditing.toggle() }

    public func refresh() async {
        guard let permissionSource else { return }
        permission = await permissionSource.current()
    }
    public func requestAccess() async {
        guard let permissionSource else { return }
        permission = await permissionSource.request()
    }

    public func move(from source: IndexSet, toOffset destination: Int) {
        var next = preferences.document.resolvedMicrophones
        next.move(fromOffsets: source, toOffset: destination)
        preferences.update { $0.microphones = next }
    }

    public func forget(_ id: String) {
        var next = preferences.document.resolvedMicrophones
        next.removeAll { $0.storageKey == id }
        preferences.update { $0.microphones = next }
    }

    public static func live(
        preferences: SettingsPreferences,
        onOpenSystemSettings: @escaping () -> Void = {},
        onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }
    ) -> SettingsMicrophonePageModel {
        #if os(iOS)
        SettingsMicrophonePageModel(
            preferences: preferences,
            permissionSource: AVAudioSessionMicrophonePermission(),
            onOpenSystemSettings: onOpenSystemSettings,
            onOpen: onOpen
        )
        #else
        SettingsMicrophonePageModel(
            preferences: preferences,
            permission: .granted,
            onOpenSystemSettings: onOpenSystemSettings,
            onOpen: onOpen
        )
        #endif
    }
}

enum SettingsMicrophoneCopy {
    struct Info {
        var label: String
        var row: String
        var rowDescription: String
        var symbol: String
    }

    static func info(_ kind: SettingsMicrophoneKind) -> Info {
        switch kind {
        case .wired:
            Info(label: "Wired", row: "Other wired", rowDescription: "Headsets and USB microphones not listed", symbol: "cable.connector")
        case .bluetooth:
            Info(label: "Bluetooth", row: "Other Bluetooth", rowDescription: "AirPods, headsets, and cars not listed", symbol: "headphones")
        case .builtIn:
            Info(label: "Built-in", row: "Built-in microphone", rowDescription: "The microphone on this device", symbol: "iphone")
        case .carPlay:
            Info(label: "CarPlay", row: "CarPlay", rowDescription: "The car’s microphone", symbol: "car")
        }
    }

    static func row(_ entry: SettingsMicrophoneEntry, position: Int, count: Int) -> SettingsMicrophoneRowState {
        let copy = info(entry.kind)
        let title = entry.isDevice ? (entry.name ?? copy.row) : copy.row
        let subtitle = entry.isDevice ? copy.label : copy.rowDescription
        return SettingsMicrophoneRowState(
            id: entry.storageKey,
            title: title,
            subtitle: subtitle,
            symbol: copy.symbol,
            canForget: entry.isDevice,
            accessibilityLabel: title + ", " + copy.label + ", " + String(position) + " of " + String(count)
        )
    }
}

