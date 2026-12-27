import SwiftUI

/// "Remove from this device?" confirmation shown before a paired machine is removed
/// (RN use-remote-environment-registry.ts:205-239). Nothing is removed until Remove is tapped.
public struct MachineRemovalConfirmation: Identifiable, Sendable, Equatable {
    public let environmentId: String
    public let label: String
    public let isRelayManaged: Bool
    /// Machines reached only through this one (RN hub-dependents.ts); empty when none.
    public let dependentLabels: [String]

    public var id: String { environmentId }

    public init(environmentId: String, label: String, isRelayManaged: Bool = false, dependentLabels: [String] = []) {
        self.environmentId = environmentId
        self.label = label
        self.isRelayManaged = isRelayManaged
        self.dependentLabels = dependentLabels
    }

    public static var title: String { GoatL10n.sourceText("Remove from this device?") }
    public static var cancelTitle: String { GoatL10n.sourceText("Cancel") }
    public static var removeTitle: String { GoatL10n.sourceText("Remove") }

    public var message: String {
        let dependents = HubDependents.notice(dependentLabels: dependentLabels, hubLabel: label).map { "\n\n\($0)" } ?? ""
        if isRelayManaged {
            return GoatL10n.sourceText("Forget \(label) and its cached threads on this device.") + dependents + "\n\n"
                + GoatL10n.sourceText("It stays on your GOAT Connect account and keeps its host space. Deregister it under GOAT Account → GOAT Connect to free it.")
        }
        return GoatL10n.sourceText("Forget \(label) and its cached threads on this device. Switch it off instead to keep it saved.") + dependents
    }
}

/// What removing a hub also removes from this phone (RN state/hub-dependents.ts).
public enum HubDependents {
    public static func notice(dependentLabels: [String], hubLabel: String) -> String? {
        guard !dependentLabels.isEmpty else { return nil }
        guard dependentLabels.count > 1 else {
            return GoatL10n.sourceText("\(dependentLabels[0]) is reached only through \(hubLabel), so it goes too, with its drafts and unsent messages.")
        }
        let joined = GoatL10n.sourceText("\(dependentLabels.dropLast().joined(separator: ", ")) and \(dependentLabels[dependentLabels.count - 1])")
        return GoatL10n.sourceText("\(joined) are reached only through \(hubLabel), so they go too, with their drafts and unsent messages.")
    }
}

extension View {
    /// Presents the system alert for `item`; `onRemove` runs only on the destructive Remove button.
    public func machineRemovalConfirmation(
        _ item: Binding<MachineRemovalConfirmation?>,
        onRemove: @escaping (MachineRemovalConfirmation) -> Void
    ) -> some View {
        alert(
            MachineRemovalConfirmation.title,
            isPresented: Binding(
                get: { item.wrappedValue != nil },
                set: { if !$0 { item.wrappedValue = nil } }
            ),
            presenting: item.wrappedValue
        ) { confirmation in
            Button(MachineRemovalConfirmation.cancelTitle, role: .cancel) {}
            Button(MachineRemovalConfirmation.removeTitle, role: .destructive) {
                onRemove(confirmation)
            }
        } message: { confirmation in
            Text(confirmation.message)
        }
    }
}
