import SwiftUI

/// Words of a request card that say where the request is and who can answer it.
enum InboxRequestCopy {
    static func error(_ message: String, _ locale: Locale) -> String {
        switch message {
        case "Could not open this handoff. Check its status and your permissions.":
            return GoatL10n.sourceText("Could not open this handoff. Check its status and your permissions.", locale: locale)
        case "Choose an option before submitting.":
            return GoatL10n.sourceText("Choose an option before submitting.", locale: locale)
        case "Choose or type an answer before submitting.":
            return GoatL10n.sourceText("Choose or type an answer before submitting.", locale: locale)
        case "Enter both username and password before saving.":
            return GoatL10n.sourceText("Enter both username and password before saving.", locale: locale)
        case "Enter valid card details before saving.":
            return GoatL10n.sourceText("Enter valid card details before saving.", locale: locale)
        case "Enter a secret value before saving.":
            return GoatL10n.sourceText("Enter a secret value before saving.", locale: locale)
        default: return GoatCoreErrorText.shown(message, locale: locale)
        }
    }

    static func submitAnswers(_ locale: Locale) -> String { GoatL10n.sourceText("Submit answers", ko: "답변 보내기", locale: locale) }

    static func askedBy(_ parent: String, _ locale: Locale) -> String {
        GoatL10n.sourceText("Asked by an agent in \(parent)", locale: locale)
    }

    static func handledFirst(by parent: String?, _ locale: Locale) -> String {
        guard let parent else {
            return GoatL10n.sourceText("Its parent agent is handling this first. You can still answer.", locale: locale)
        }
        return GoatL10n.sourceText("\(parent) is handling this first. You can still answer.", locale: locale)
    }

    static func handedOver(by name: String, reason: String, _ locale: Locale) -> String {
        GoatL10n.sourceText("Handed to you by \(name): \(reason)", locale: locale)
    }

    static func checking(_ locale: Locale) -> String {
        GoatL10n.sourceText("Checking this decision before you answer.", locale: locale)
    }

    static func openForAttachments(_ locale: Locale) -> String {
        GoatL10n.sourceText("To answer with attachments, open the thread.", locale: locale)
    }

    static func waiting(_ locale: Locale) -> String {
        GoatL10n.string(forKey: "threads_waiting_for_thread_update", defaultValue: "Waiting for thread update…", locale: locale)
    }

    static func loading(_ machine: String, _ locale: Locale) -> String {
        GoatL10n.sourceText("Loading the request from \(machine)…", ko: "\(machine)에서 요청을 불러오는 중…", locale: locale)
    }

    static func unreachable(_ machine: String, _ locale: Locale) -> String {
        GoatL10n.sourceText("Could not load the request from \(machine).", ko: "\(machine)에서 요청을 불러오지 못했습니다.", locale: locale)
    }

    static func closed(_ locale: Locale) -> String {
        GoatL10n.sourceText(
            "This request can no longer be answered here. Open the thread to see what happened.",
            ko: "이 요청에는 더 이상 여기서 답할 수 없습니다. 스레드를 열어 진행 상황을 확인하세요.", locale: locale
        )
    }

    static func changed(_ locale: Locale) -> String {
        GoatL10n.sourceText(
            "The request changed before your answer was sent. Check it and answer again.",
            ko: "답변을 보내기 전에 요청이 바뀌었습니다. 확인한 뒤 다시 답해 주세요.", locale: locale
        )
    }

    static func ownerOnly(_ machine: String, _ locale: Locale) -> String {
        GoatL10n.sourceText("Answer this in GOAT on \(machine).", ko: "\(machine)의 GOAT에서 답해 주세요.", locale: locale)
    }

    /// Shown only when the computer said that this phone may not operate.
    static func noPermission(_ kind: InboxDecisionKind, _ locale: Locale) -> String {
        switch kind {
        case .approval:
            GoatL10n.sourceText("This connection cannot respond to approvals.", ko: "이 연결로는 승인 요청에 답할 수 없습니다.", locale: locale)
        case .userInput:
            GoatL10n.sourceText("This connection cannot submit answers.", ko: "이 연결로는 답변을 보낼 수 없습니다.", locale: locale)
        case .decision:
            GoatL10n.sourceText("This connection cannot answer decisions.", ko: "이 연결로는 결정에 답할 수 없습니다.", locale: locale)
        case .secret:
            GoatL10n.sourceText("This connection cannot respond to secret requests.", ko: "이 연결로는 비밀 값 요청에 답할 수 없습니다.", locale: locale)
        case .handoff:
            GoatL10n.sourceText("This connection cannot respond to handoffs.", ko: "이 연결로는 넘겨받은 작업에 답할 수 없습니다.", locale: locale)
        }
    }

    /// The app writes the resend question itself, so its words follow the app's language. Other questions stay as asked.
    static func header(of question: InboxQuestion, _ locale: Locale) -> String? {
        guard question.id == "goat2:resend" else { return question.header }
        return GoatL10n.sourceText("Delivery uncertain", ko: "전달 여부를 알 수 없음", locale: locale)
    }

    static func label(of option: InboxQuestionOption, in question: InboxQuestion, _ locale: Locale) -> String {
        guard question.id == "goat2:resend" else { return option.label }
        switch option.answerValue {
        case "resend": return GoatL10n.sourceText("Resend", ko: "다시 보내기", locale: locale)
        case "dropped": return GoatL10n.sourceText("Drop", ko: "버리기", locale: locale)
        default: return option.label
        }
    }
}

/// What the card says while the request cannot be answered from it.
struct InboxRequestStatusView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let item: InboxDecisionItem
    let access: InboxRequestAccess
    /// The row above already names the request.
    let showsTitle: Bool
    let onRetry: () -> Void

    static func line(for state: InboxRequestPhase, machine: String, _ locale: Locale) -> String? {
        switch state {
        case .ready, .submitting: nil
        case .needsLoading, .loading: InboxRequestCopy.loading(machine, locale)
        case .unreachable: InboxRequestCopy.unreachable(machine, locale)
        case .stale, .unsupported: InboxRequestCopy.closed(locale)
        case .ownerOnly: InboxRequestCopy.ownerOnly(machine, locale)
        case .resolved: InboxRequestCopy.waiting(locale)
        }
    }

    var body: some View {
        let copyLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 12) {
            if showsTitle {
                Text(item.title)
                    .goatScaledFont(size: 17, weight: .bold)
                    .foregroundStyle(palette.foreground.color)
            }
            if access.state == .ownerOnly, let detail = item.approval?.detail, detail != item.title {
                Text(detail)
                    .goatScaledFont(size: 14)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
            }
            HStack(spacing: 8) {
                if access.state == .loading || access.state == .needsLoading { ProgressView().controlSize(.small) }
                Text(Self.line(for: access.state, machine: access.machineName ?? item.machineID, copyLocale) ?? "")
                    .goatScaledFont(size: 14)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .accessibilityElement(children: .combine)
            if access.state == .unreachable || access.state == .stale {
                InboxSubmitPill(title: GoatL10n.string(.actionRetry, locale: copyLocale), isEnabled: true, action: onRetry)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
