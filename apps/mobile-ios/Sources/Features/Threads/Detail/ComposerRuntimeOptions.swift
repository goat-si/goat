import Foundation

/// Runtime rows for the composer picker.
/// RN `apps/mobile/src/features/threads/thread-settings-options.ts:3-44` (65516bca12).
public enum ComposerRuntimeOptions {
    public struct Choice: Identifiable, Sendable, Equatable, Hashable {
        public var id: String { mode.rawValue }
        public let mode: ComposerRuntimeMode
        public let label: String
        public let description: String

        public init(mode: ComposerRuntimeMode, label: String, description: String) {
            self.mode = mode
            self.label = label
            self.description = description
        }
    }

    /// Canonical order: Supervised, Auto-accept edits, Auto, Full access (`thread-settings-options.ts:7-28`).
    /// Made on each use, so the words follow the language of the app.
    public static var all: [Choice] {
        ComposerRuntimeMode.allCases.map { Choice(mode: $0, label: $0.label, description: $0.detail) }
    }

    /// Empty `supportedRuntimeModes` means all four (`thread-settings-options.ts:30-36`).
    public static func choices(for model: ComposerModelOption?) -> [Choice] {
        let supported = model?.supportedRuntimeModes ?? []
        guard !supported.isEmpty else { return all }
        return all.filter { supported.contains($0.mode) }
    }

    /// Snap to the first remaining row only when the picker can write the mode.
    /// RN `compatibleRuntimeModeForChoices` (`thread-settings-options.ts:37-44`) and the
    /// `onUpdateRuntimeMode` gate (`thread-settings-session.tsx:429`).
    public static func displayed(
        current: ComposerRuntimeMode,
        choices: [Choice],
        canUpdate: Bool
    ) -> ComposerRuntimeMode {
        guard canUpdate else { return current }
        if choices.contains(where: { $0.mode == current }) { return current }
        return choices.first?.mode ?? current
    }
}
