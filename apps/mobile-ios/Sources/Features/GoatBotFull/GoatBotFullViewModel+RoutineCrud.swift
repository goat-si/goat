import Foundation

/// Routine create, edit and delete on GOAT Bot Home, as the trunk behaves today: every host is read-only, so Home shows
/// no check-in form, no Edit or Delete, and the desktop note. The R16-10, R16-11 and R16-15 commits replace this.
extension GoatBotFullViewModel {
    var routinesListed: Bool { bot?.isConnected == true && homePhase == .loaded }
    public var canManageRoutines: Bool { false }
    public var showsCheckInForm: Bool { false }
    public var checkInExists: Bool { false }
    public var showsCheckInButton: Bool { false }
    public var showsCheckInFields: Bool { false }
    public var checkInSaveDisabled: Bool { true }
    public func openCheckIn() {}
    public func cancelCheckIn() {}
    public func setCheckInTime(_ timeOfDay: String) {}
    public func toggleCheckInDay(_ day: Int) {}
    public func saveCheckIn() async {}

    public var showsRoutineCrudControls: Bool { false }
    public var showsRoutineEdit: Bool { false }
    public var routinesFootnote: String? { routinesListed ? GoatBotRoutineCopy.footnote : nil }
    public func webhookNote(for routine: GoatBotRoutine) -> String? { routine.webhookNote }
    public func isRoutineCrudDisabled(_ routine: GoatBotRoutine) -> Bool { true }
    public func editRoutine(_ routineID: String) {}
    public func requestDeleteRoutine(_ routineID: String) {}
    public func cancelDeleteRoutine() {}
    public func confirmDeleteRoutine() async {}
}
