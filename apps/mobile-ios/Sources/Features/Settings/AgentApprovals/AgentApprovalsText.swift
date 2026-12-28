import Foundation

/// Localized copy mirroring `apps/web/src/i18n/translations/{en,ko}/settings.json` (`settings.agentApprovals.*`).
struct AgentApprovalsText {
    let locale: Locale

    private var isKorean: Bool { GoatSupportedLocale.resolve(from: locale) == .ko }

    private func copy(_ en: GoatL10nSourceText, ko: String) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    private func ctxCopy(_ en: GoatL10nSourceText) -> String {
        GoatL10n.sourceTextInContext("agentApprovals", en, locale: locale)
    }

    var title: String { copy("Agent approvals", ko: "에이전트 승인") }
    var description: String {
        copy(
            "Requests that wait for you, and actions of connected apps that you always allow.",
            ko: "내 답을 기다리는 요청과, 연결된 앱에서 항상 허용한 작업입니다."
        )
    }
    var openInbox: String { copy("Open Inbox", ko: "대기함 열기") }
    var leasesTitle: String { copy("Approved for a limited time", ko: "일정 시간 동안 승인됨") }
    var standingTitle: String { ctxCopy("Always allowed") }
    var standingDescription: String {
        copy(
            "These actions of connected apps run without asking you. They stay allowed until you revoke them.",
            ko: "연결된 앱의 이 작업은 묻지 않고 실행됩니다. 철회할 때까지 계속 허용됩니다."
        )
    }
    var remoteNote: String {
        copy(
            "These actions run on that machine without asking. Open Settings on that machine to revoke them.",
            ko: "이 작업은 해당 컴퓨터에서 묻지 않고 실행됩니다. 철회하려면 그 컴퓨터에서 설정을 여세요."
        )
    }
    var receiptsTitle: String { copy("Recent decisions", ko: "최근 결정") }
    var loading: String { copy("Reading approvals…", ko: "승인을 불러오는 중…") }
    var loadFailed: String { copy("The approvals could not be read.", ko: "승인을 불러오지 못했습니다.") }
    var retry: String { copy("Retry", ko: "다시 시도") }
    var emptyTitle: String { copy("No active approvals", ko: "활성 승인 없음") }
    var emptyDetail: String {
        copy(
            "When you always allow a request of a connected app, it appears here. Rules for single tools are in Connectors.",
            ko: "연결된 앱의 요청을 항상 허용하면 여기에 표시됩니다. 도구별 규칙은 커넥터에 있습니다."
        )
    }
    var revoke: String { ctxCopy("Revoke") }
    var revoking: String { ctxCopy("Revoking…") }
    var revokeFailed: String {
        copy(
            "This could not be revoked and may still be active. Try again.",
            ko: "철회하지 못했습니다. 아직 허용된 상태일 수 있으니 다시 시도하세요."
        )
    }
    var undo: String { copy("Undo", ko: "실행 취소") }
    var undoing: String { copy("Undoing…", ko: "실행 취소 중…") }
    var details: String { ctxCopy("Details") }
    var leaseID: String { copy("Approval ID", ko: "승인 ID") }
    var planHash: String { copy("Plan hash", ko: "계획 해시") }
    var unverified: String {
        copy("Written by the agent, not verified", ko: "에이전트가 쓴 내용이며 확인되지 않았습니다")
    }
    var targetLabel: String { copy("Target", ko: "대상") }
    var scopeLabel: String { copy("Scope", ko: "범위") }
    var originLabel: String { copy("Origin", ko: "출처") }
    var leaseDurationLabel: String { copy("Lease duration", ko: "허용 기간") }

    func waiting(_ count: Int) -> String {
        copy("Requests waiting for you: \(count)", ko: "답을 기다리는 요청: \(count)개")
    }

    func riskLabel(_ risk: ApprovalRiskClass) -> String {
        switch risk {
        case .r1: "R1 · \(copy("Low risk", ko: "낮은 위험"))"
        case .r2: "R2 · \(copy("Medium risk", ko: "중간 위험"))"
        case .r3: "R3 · \(copy("High risk", ko: "높은 위험"))"
        case .r4: "R4 · \(copy("Critical risk", ko: "매우 높은 위험"))"
        }
    }

    func timeLeft(_ compact: String) -> String {
        let shown = isKorean ? localizeDuration(compact) : compact
        return copy("\(shown) left", ko: "\(shown) 남음")
    }

    func leaseDurationValue(_ compact: String) -> String {
        isKorean ? localizeDuration(compact) : compact
    }

    func onlyBot(_ bot: String) -> String {
        copy("Only for \(bot)", ko: "\(bot)만 해당")
    }

    func since(_ ms: Int64) -> String {
        let formatter = DateFormatter()
        formatter.locale = locale
        formatter.dateStyle = .medium
        formatter.timeStyle = .none
        let date = formatter.string(from: Date(timeIntervalSince1970: Double(ms) / 1000.0))
        return copy("Allowed since \(date)", ko: "\(date)부터 허용")
    }

    func decidedAt(_ ms: Int64) -> String {
        let formatter = DateFormatter()
        formatter.locale = locale
        formatter.dateStyle = .medium
        formatter.timeStyle = .short
        return formatter.string(from: Date(timeIntervalSince1970: Double(ms) / 1000.0))
    }

    func statusLabel(_ status: ApprovalReceiptStatus, undo: ApprovalReceiptUndoState?) -> String {
        if undo == .undone { return copy("Undone", ko: "실행 취소됨") }
        switch status {
        case .accepted: return copy("Accepted", ko: "수락됨")
        case .rejected: return copy("Rejected", ko: "거부됨")
        case .unknownOutcome: return copy("Outcome unknown", ko: "결과 알 수 없음")
        }
    }

    func revokeForA11y(_ target: String) -> String {
        copy("Revoke approval: \(target)", ko: "승인 철회: \(target)")
    }

    func undoForA11y(_ target: String) -> String {
        copy("Undo on \(target)", ko: "실행 취소: \(target)")
    }

    func undoFailed(_ machine: String) -> String {
        copy(
            "This could not be undone. Check \(machine) before you try again.",
            ko: "실행을 취소하지 못했습니다. 다시 시도하기 전에 \(machine)의 상태를 확인하세요."
        )
    }

    func unknownHint(_ machine: String) -> String {
        copy(
            "\(machine) did not confirm the result. Check it there before you try again.",
            ko: "\(machine)에서 결과를 확인해 주지 않았습니다. 다시 시도하기 전에 그 컴퓨터에서 확인하세요."
        )
    }

    func showAll(_ count: Int) -> String {
        copy("Show all \(count)", ko: "\(count)개 모두 보기")
    }

    private func localizeDuration(_ compact: String) -> String {
        var out = compact
            .replacingOccurrences(of: "h ", with: "시간 ")
            .replacingOccurrences(of: "m ", with: "분 ")
        if out.hasSuffix("h") { out = String(out.dropLast()) + "시간" }
        if out.hasSuffix("m") { out = String(out.dropLast()) + "분" }
        if out.hasSuffix("s") { out = String(out.dropLast()) + "초" }
        return out
    }
}
