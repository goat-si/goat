import Foundation

/// R16-10: "Check in on me" on GOAT Bot Home (RN MobileBotCheckInForm.tsx, MobileBotRoutines.tsx:104-117). It shows only
/// on a host that reports routine create, edit and delete, while this phone holds settings:write.
extension GoatBotFullViewModel {
    // MARK: - Access

    /// RN `listed`: the routines were read from a connected computer.
    var routinesListed: Bool { bot?.isConnected == true && homePhase == .loaded }

    /// RN canManage = supportsRoutineCrud && canWrite.
    public var canManageRoutines: Bool { routineEdit.access.canManage }

    /// RN shows the check-in form on a host with routine create, edit and delete while this phone can write, once the
    /// routines are read and the bot's thread is known (MobileBotRoutines.tsx:104-117).
    public var showsCheckInForm: Bool {
        canManageRoutines && routinesListed && routineEdit.access.botThreadID != nil
    }

    /// The bot already has its check-in (RN findCheckInRoutine, by id so a rename keeps it).
    public var checkInExists: Bool {
        guard let thread = routineEdit.access.botThreadID else { return false }
        let id = GoatBotCheckIn.routineID(botThreadID: thread)
        return routines.contains { $0.id == id }
    }

    /// RN MobileBotCheckInForm shows "Check in on me" while the bot has no check-in, and nothing while it has one and the form
    /// is closed (MobileBotCheckInForm.tsx:59-71).
    public var showsCheckInButton: Bool { showsCheckInForm && !routineEdit.checkIn.open && !checkInExists }

    public var showsCheckInFields: Bool { showsCheckInForm && routineEdit.checkIn.open }

    /// RN Save is disabled with no bot or while a save runs.
    public var checkInSaveDisabled: Bool { bot == nil || routineEdit.checkIn.saving }

    // MARK: - Intents

    public func openCheckIn() {
        guard showsCheckInForm else { return }
        routineEdit.checkIn.open = true
    }

    /// RN Cancel: closes the draft, counting it as a change and keeping a save that still runs.
    public func cancelCheckIn() {
        routineEdit.checkIn = routineEdit.checkIn.closed()
    }

    public func setCheckInTime(_ timeOfDay: String) {
        routineEdit.checkIn.timeOfDay = timeOfDay
        routineEdit.checkIn.edits += 1
    }

    /// RN toggleDay: the last selected day cannot be removed.
    public func toggleCheckInDay(_ day: Int) {
        let current = routineEdit.checkIn.weekdays
        let next = current.contains(day) ? current.filter { $0 != day } : current + [day]
        guard !next.isEmpty else { return }
        routineEdit.checkIn.weekdays = next
        routineEdit.checkIn.edits += 1
    }

    /// RN save (MobileBotCheckInForm.tsx:76-115): one request at a time. It settles only if it is still the draft's own
    /// save, and closes the form only if nothing changed while it saved. The list then reads the new routine.
    public func saveCheckIn() async {
        guard let bot, let thread = routineEdit.access.botThreadID, showsCheckInForm, !routineEdit.checkIn.saving else { return }
        let saved = routineEdit.checkIn.edits
        routineEdit.lastCheckInRequest += 1
        let request = routineEdit.lastCheckInRequest
        let captured = homeGeneration
        routineEdit.checkIn.pending = request
        routineEdit.checkIn.error = nil
        let draft = routineEdit.checkIn
        do {
            try await service.upsertCheckIn(
                botID: bot.id,
                botThreadID: thread,
                timeOfDay: draft.timeOfDay,
                weekdays: GoatBotCheckIn.normalized(draft.weekdays)
            )
            guard captured == homeGeneration, routineEdit.checkIn.pending == request else { return }
            if routineEdit.checkIn.edits == saved {
                var closed = GoatBotCheckInDraft()
                closed.edits = routineEdit.checkIn.edits
                routineEdit.checkIn = closed
            } else {
                routineEdit.checkIn.pending = nil
            }
            reloadHome(inPlace: true)
        } catch {
            guard captured == homeGeneration, routineEdit.checkIn.pending == request else { return }
            routineEdit.checkIn.pending = nil
            if !(error is CancellationError) {
                routineEdit.checkIn.error = GoatBotRoutineCrudCopy.saveFailed(Self.message(for: error))
            }
        }
    }
}
