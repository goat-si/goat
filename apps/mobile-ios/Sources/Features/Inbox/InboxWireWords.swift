import Foundation

/// Words a computer sends in English for an approval or a handoff. The ones GOAT itself uses follow the app's language.
/// Any other word stays as the computer sent it.
enum InboxWireWords {
    static func localized(_ word: String, _ locale: Locale) -> String {
        func text(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: locale) }
        return switch word.lowercased() {
        case "approve": text("Approve")
        case "approve for session": text("Approve for session")
        case "allow for session": text("Allow for session")
        case "allow once": text("Allow once")
        case "allow session": text("Allow session")
        case "always allow", "allow always": text("Always allow")
        case "decline": text("Decline")
        case "deny": text("Deny")
        case "reject": text("Reject")
        case "cancel": text("Cancel")
        case "continue": text("Continue")
        case "waiting": text("Waiting")
        case "pending": text("Pending")
        case "opened": text("Opened")
        case "completed": text("Completed")
        case "approved": text("Approved")
        case "declined": text("Declined")
        case "cancelled": text("Cancelled")
        case "expired": text("Expired")
        case "failed": text("Failed")
        case "desktop": text("Desktop")
        case "browser": text("Browser")
        case "approval": text("Approval")
        case "handoff": text("Handoff")
        case "run a command": text("Run a command")
        case "edit files": text("Edit files")
        case "read files": text("Read files")
        case "network access": text("Network access")
        case "use a tool": text("Use a tool")
        case "permission required": text("Permission required")
        case "approval required": text("Approval required")
        case "decision required": text("Decision required")
        case "host requested input": text("Host requested input")
        default: word
        }
    }
}

extension InboxApprovalOption {
    func localizedLabel(_ locale: Locale) -> String { InboxWireWords.localized(label, locale) }
}

extension InboxHandoffRequest {
    /// Where the step is and how it stands, "Desktop · Pending" for one.
    func metaLabel(_ locale: Locale) -> String {
        let place = switch target {
        case .desktop: "Desktop"
        case .browser: "Browser"
        case .other: kindLabel
        }
        return "\(InboxWireWords.localized(place, locale)) · \(InboxWireWords.localized(stateLabel, locale))"
    }
}
