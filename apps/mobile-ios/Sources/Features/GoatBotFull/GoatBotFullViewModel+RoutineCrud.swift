import Foundation

/// R16-11: Edit and Delete on GOAT Bot Home routines, and the notes that change with them (RN MobileBotRoutines.tsx).
/// They show only on a host that reports routine create, edit and delete.
extension GoatBotFullViewModel {
    // MARK: - What Home shows

    /// RN supportsRoutineCrud: the host reports routine create, edit and delete.
    public var showsRoutineCrudControls: Bool { routineEdit.access.crud }

    /// R16-15: Edit opens Settings › Scheduled tasks, so it shows only while that page can open.
    public var showsRoutineEdit: Bool { showsRoutineCrudControls && navigation.scheduledTasksAvailable() }

    /// RN footnote (MobileBotRoutines.tsx:90-96): none when this phone can manage routines, the permission note when it
    /// cannot, and the desktop note on a host without routine create, edit and delete.
    public var routinesFootnote: String? {
        guard routinesListed else { return nil }
        guard showsRoutineCrudControls else { return GoatBotRoutineCopy.footnote }
        return canManageRoutines ? nil : GoatBotRoutineCrudCopy.settingsWriteRequired
    }

    /// RN webhook note (MobileBotRoutines.tsx:350-362). "Rotate its signing secret from Edit." names the Edit control,
    /// so it reads that way only while Edit shows and can be used.
    public func webhookNote(for routine: GoatBotRoutine) -> String? {
        routine.webhookNote(rotateFromEdit: showsRoutineEdit && canManageRoutines)
    }

    /// RN Edit and Delete are disabled without settings:write or while the row is busy.
    public func isRoutineCrudDisabled(_ routine: GoatBotRoutine) -> Bool {
        !canManageRoutines || routinesBusy.contains(routine.id)
    }

    // MARK: - Intents

    /// RN editRoutine: Settings › Scheduled tasks over the chat, only for a phone that can manage routines.
    public func editRoutine(_ routineID: String) {
        guard canManageRoutines, showsRoutineEdit, routines.contains(where: { $0.id == routineID }) else { return }
        navigation.openScheduledTasks()
    }

    /// RN requestDelete: asks "Delete routine?" with the routine's title.
    public func requestDeleteRoutine(_ routineID: String) {
        guard showsRoutineCrudControls, let routine = routines.first(where: { $0.id == routineID }),
              !isRoutineCrudDisabled(routine) else { return }
        routineEdit.pendingDelete = GoatBotRoutineDeleteConfirmation(routineID: routineID, routineTitle: routine.title)
    }

    public func cancelDeleteRoutine() { routineEdit.pendingDelete = nil }

    /// The Delete routine dialog's presentation.
    public var deleteConfirmationPresented: Bool {
        get { routineEdit.pendingDelete != nil }
        set { _ = newValue }
    }

    /// The dialog's Delete action, for the routine it confirms.
    public func confirmDeleteRoutine(_ confirmation: GoatBotRoutineDeleteConfirmation) async {
        await confirmDeleteRoutine()
    }

    /// RN deleteRoutine: the row is busy while the request runs, and a refusal shows under the row.
    public func confirmDeleteRoutine() async {
        guard let confirmation = routineEdit.pendingDelete, let bot else { return }
        routineEdit.pendingDelete = nil
        let routineID = confirmation.routineID
        guard let routine = routines.first(where: { $0.id == routineID }), !isRoutineCrudDisabled(routine) else { return }
        routinesBusy.insert(routineID)
        routineEdit.deleteErrors[routineID] = nil
        let captured = homeGeneration
        do {
            try await service.deleteRoutine(botID: bot.id, routineID: routineID)
            guard captured == homeGeneration else { return }
            routinesBusy.remove(routineID)
            routines.removeAll { $0.id == routineID }
            routineEdit.deletedSinceLoad.insert(routineID)
            expandedRoutineIDs.remove(routineID)
            openRunByRoutineID[routineID] = nil
        } catch {
            guard captured == homeGeneration else { return }
            routinesBusy.remove(routineID)
            guard !(error is CancellationError) else { return }
            routineEdit.deleteErrors[routineID] = GoatBotRoutineCrudCopy.deleteFailed(Self.message(for: error))
        }
    }
}
