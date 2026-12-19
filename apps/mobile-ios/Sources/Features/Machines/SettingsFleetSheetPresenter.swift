import Observation
import SwiftUI

/// The Machines pill's fleet sheet (RN FleetSwitcherSheet, owned by the pairing lane). The sheet closes itself;
/// an action it asks for (open a machine, pair) runs once it is gone (FleetSwitcherSheet.tsx:135-138).
@Observable
@MainActor
public final class SettingsFleetSheetPresenter {
    public var isPresented = false
    @ObservationIgnored private var pending: (@MainActor () -> Void)?

    public init() {}

    public func open() { isPresented = true }

    public func runAfterDismiss(_ action: @escaping @MainActor () -> Void) { pending = action }

    public func didDismiss() {
        let action = pending
        pending = nil
        action?()
    }
}

/// Builds the fleet sheet; `after` queues an action that runs once the sheet has closed.
public typealias SettingsFleetSheetBuilder = @MainActor (
    _ after: @escaping @MainActor (@escaping @MainActor () -> Void) -> Void
) -> AnyView

/// Keeps the Machines page's view model and its fleet sheet presenter for the life of the pushed page.
@MainActor
final class SettingsMachinesPageState {
    let model: SettingsMachinesViewModel
    let fleet: SettingsFleetSheetPresenter?

    init(model: SettingsMachinesViewModel, fleet: SettingsFleetSheetPresenter?) {
        self.model = model
        self.fleet = fleet
    }
}
