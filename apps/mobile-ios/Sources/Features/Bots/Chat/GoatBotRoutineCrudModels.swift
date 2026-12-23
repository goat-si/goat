import Foundation

// Native port of RN routine create, edit and delete on GOAT Bot Home (B-09, #6416). Every visible string is copied from
// the RN source cited beside it.

/// What this phone may do with the bot's routines on its computer (RN MobileBotRoutines.tsx:60-68).
public struct GoatBotRoutineAccess: Sendable, Equatable, Hashable {
    /// RN `host_status.mobileRoutineCrud === true` on a GOAT 2 paired phone (hostRoutineCrud.ts:21-29). A host that does
    /// not report it, or a client that cannot read it, is read-only.
    public let crud: Bool
    /// RN `serverEnvironment.upsertScheduledTask.permissionAtom`: an owner phone holding settings:write
    /// (clientRpcPermissions.ts:448-456).
    public let canWrite: Bool
    /// RN `botThreadId`: the bot's own thread, which keys its check-in.
    public let botThreadID: String?

    public init(crud: Bool, canWrite: Bool, botThreadID: String?) {
        self.crud = crud
        self.canWrite = canWrite
        self.botThreadID = botThreadID
    }

    /// Today's operational rows: no create, edit or delete.
    public static let readOnly = GoatBotRoutineAccess(crud: false, canWrite: false, botThreadID: nil)

    /// RN canManage = supportsRoutineCrud && canWrite.
    public var canManage: Bool { crud && canWrite }
}

/// RN checkInPreset.ts (packages/goat2-client/runtime/scheduledTasks/checkInPreset.ts:11-65).
public enum GoatBotCheckIn {
    public static let title = "Check in"
    public static let prompt = "Look over my GOAT Bot tasks: anything failed, stuck, waiting on my answer, or finished since you last checked in. If something needs me, tell me in one short message. If nothing needs me, report no update."
    public static let defaultTime = "09:00"
    /// Monday to Friday (0 is Sunday).
    public static let defaultWeekdays = [1, 2, 3, 4, 5]
    /// RN WEEK_ORDER (MobileBotCheckInForm.tsx:29): Monday first.
    public static let weekOrder = [1, 2, 3, 4, 5, 6, 0]
    /// RN WEEKDAY_LABELS (scheduleLabel.ts:4), by weekday number.
    public static let weekdayLabels = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]

    /// One check-in per bot: the id comes from the bot's thread, so a repeated save updates it.
    public static func routineID(botThreadID: String) -> String { "goat-bot-check-in:\(botThreadID)" }

    /// The weekdays a save sends: each once, in order (checkInRoutineInput).
    public static func normalized(_ weekdays: [Int]) -> [Int] { Array(Set(weekdays)).sorted() }
}

/// The check-in being set up (RN mobileCheckInDraft.ts). `edits` counts changes and never goes back, Cancel included,
/// so a save that finishes knows whether it saved these. `pending` is the running save's request, which Cancel keeps.
public struct GoatBotCheckInDraft: Sendable, Equatable {
    public var open = false
    public var timeOfDay = GoatBotCheckIn.defaultTime
    public var weekdays = GoatBotCheckIn.defaultWeekdays
    public var edits = 0
    public var pending: Int?
    public var error: String?

    public init() {}

    public var saving: Bool { pending != nil }

    /// RN closedCheckInDraft: a closed draft that still counts its edits and keeps a save that is still running.
    func closed() -> GoatBotCheckInDraft {
        var draft = GoatBotCheckInDraft()
        draft.edits = edits + 1
        draft.pending = pending
        return draft
    }
}

/// RN Dialog.confirm for Delete (MobileBotRoutines.tsx:285-295).
public struct GoatBotRoutineDeleteConfirmation: Identifiable, Sendable, Equatable {
    public var id: String { routineID }
    public let routineID: String
    /// The routine's title, the dialog's message.
    public let message: String

    public init(routineID: String, routineTitle: String) {
        self.routineID = routineID
        message = routineTitle
    }

    public var title: String { GoatL10n.string(.goatBotRoutineDeleteTitle) }
    public var confirmText: String { GoatL10n.string(.actionDelete) }
    public var cancelText: String { GoatL10n.string(.actionCancel) }
}

/// RN Dialog.confirm (apps/mobile/src/components/ui/Dialog.tsx:10-19): a system alert with Cancel first, then the
/// confirm action, so Cancel always shows.
public struct GoatBotConfirmAlert: Sendable, Equatable {
    public enum Role: Sendable, Equatable {
        case cancel
        case destructive
        case standard
    }

    public struct Action: Sendable, Equatable {
        public let title: String
        public let role: Role

        public init(_ title: String, role: Role) {
            self.title = title
            self.role = role
        }
    }

    public let title: String
    public let message: String
    public let actions: [Action]

    public init(title: String, message: String, actions: [Action]) {
        self.title = title
        self.message = message
        self.actions = actions
    }
}

public extension GoatBotRoutineDeleteConfirmation {
    /// RN requestDelete: "Delete routine?", the title, Cancel and a destructive Delete (MobileBotRoutines.tsx:285-295).
    var alert: GoatBotConfirmAlert {
        GoatBotConfirmAlert(title: title, message: message, actions: [
            .init(cancelText, role: .cancel),
            .init(confirmText, role: .destructive),
        ])
    }
}

public extension GoatBotRunConfirmation {
    /// RN requestRunNow's Dialog.confirm (MobileBotRoutines.tsx:238-251): Cancel and Run on {machine}.
    var alert: GoatBotConfirmAlert {
        GoatBotConfirmAlert(title: title, message: message, actions: [
            .init(cancelText, role: .cancel),
            .init(confirmText, role: .standard),
        ])
    }

    /// The Run-now confirmation in the given language.
    func localizedAlert(locale: Locale) -> GoatBotConfirmAlert {
        GoatBotConfirmAlert(
            title: BotL10n.chatRunConfirmTitle(machineLabel, locale),
            message: BotL10n.chatRunConfirmMessage(routineTitle, machineLabel, locale),
            actions: [
                .init(GoatBotHomeL10n.cancel(locale: locale), role: .cancel),
                .init(BotL10n.chatRunConfirmAction(machineLabel, locale), role: .standard),
            ]
        )
    }
}

/// Routine create, edit and delete state on the bot Home, kept by the view model across the sheet closing.
public struct GoatBotRoutineEditState: Sendable, Equatable {
    public var access = GoatBotRoutineAccess.readOnly
    public var checkIn = GoatBotCheckInDraft()
    public var pendingDelete: GoatBotRoutineDeleteConfirmation?
    public var deleteErrors: [String: String] = [:]
    /// Routines deleted since the current list read started. That read may predate the delete, so its result leaves
    /// them out.
    var deletedSinceLoad: Set<String> = []
    /// RN nextCheckInRequest: a save's identity, never reused, so a late reply cannot settle a later save.
    var lastCheckInRequest = 0

    public init() {}
}

public enum GoatBotRoutineCrudCopy {
    public static let checkInOnMe = "Check in on me"
    public static var time: String { BotL10n.chatCheckInTime(GoatL10n.activeLocale) }
    public static let edit = "Edit"
    public static let delete = "Delete"
    public static let cancel = "Cancel"
    public static let save = "Save"
    /// RN MobileBotRoutines.tsx:94 (existing RN key de22d6959059b1a9).
    public static let settingsWriteRequired = "Settings write permission is required on this device."

    /// RN MobileBotCheckInForm.tsx:119-121.
    public static func checkInHelp(botName: String, existing: Bool) -> String {
        existing
            ? "\(botName) already checks in on you. Save to change when."
            : "\(botName) looks over your open work and messages you only when something needs you."
    }

    /// RN MobileBotCheckInForm.tsx:125.
    public static func timeAccessibilityLabel(_ timeOfDay: String) -> String {
        BotL10n.chatCheckInTimeValue(timeOfDay, GoatL10n.activeLocale)
    }
    /// RN MobileBotCheckInForm.tsx:165.
    public static func saveFailed(_ error: String) -> String { BotL10n.chatCheckInSaveFailed(error, GoatL10n.activeLocale) }
    /// RN MobileBotRoutines.tsx:397.
    public static func deleteFailed(_ error: String) -> String { GoatL10n.format(.goatBotRoutineDeleteFailed, error) }
    /// RN MobileBotRoutines.tsx:359.
    public static var rotateFromEdit: String { GoatL10n.string(.goatBotRoutineRotateFromEdit) }
}
