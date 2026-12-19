import Foundation

/// Edit and Delete on GOAT Bot Home routines, as the trunk behaves today: every host is read-only, so Home shows no Edit
/// or Delete, and the desktop note. The R16-11 commit replaces this.
extension GoatBotFullViewModel {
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
