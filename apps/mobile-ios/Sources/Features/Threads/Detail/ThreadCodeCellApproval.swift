import SwiftUI

/// The call a script waits on, and what the script did before it (`CodeCellApprovalMeta`,
/// crates/goat2-contracts/src/log/run_events.rs).
public struct ThreadCodeCellApproval: Sendable, Equatable, Hashable {
    public struct Step: Sendable, Equatable, Hashable {
        public let path: String
        public let status: String
    }

    public let blockedPath: String
    public let blockedLine: Int?
    public let arguments: String?
    public let completedSteps: [Step]

    /// True when the host truncated long arguments (parity with Android `CodeCellApproval.isArgumentsCut`).
    public var isArgumentsCut: Bool {
        let trimmed = arguments?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.hasSuffix("… (truncated)") || trimmed.hasSuffix("... (truncated)")
    }

    init?(_ raw: Any?) {
        guard let meta = raw as? [String: Any], let path = Self.text(meta["blockedPath"]) else { return nil }
        blockedPath = path
        blockedLine = (meta["blockedLine"] as? NSNumber)?.intValue
        arguments = Self.text(meta["blockedArgsSummary"])
        completedSteps = ((meta["completedSteps"] as? [[String: Any]]) ?? []).compactMap { step in
            Self.text(step["path"]).map { Step(path: $0, status: Self.text(step["status"]) ?? "") }
        }
    }

    public init(blockedPath: String, blockedLine: Int? = nil, arguments: String? = nil, completedSteps: [Step] = []) {
        self.blockedPath = blockedPath
        self.blockedLine = blockedLine
        self.arguments = arguments
        self.completedSteps = completedSteps
    }

    private static func text(_ value: Any?) -> String? {
        let trimmed = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed?.isEmpty == false ? trimmed : nil
    }
}

/// The blocked call, its arguments and the finished steps on an approval card (`CodeCellApprovalContext.tsx`).
struct ThreadCodeCellApprovalView: View {
    let approval: ThreadCodeCellApproval
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        let blockedHeading: String = if let line = approval.blockedLine {
            "\(ThreadDetailCopy.approvalBlocked(locale)) (:\(line))"
        } else {
            ThreadDetailCopy.approvalBlocked(locale)
        }
        VStack(alignment: .leading, spacing: 10) {
            section(blockedHeading) { code(approval.blockedPath, weight: .semibold) }
            if let arguments = approval.arguments {
                section(ThreadDetailCopy.approvalArguments(locale)) {
                    ThreadFeedScrollBox(maxHeight: 120) { code(arguments).frame(maxWidth: .infinity, alignment: .leading) }
                }
            }
            if !approval.completedSteps.isEmpty {
                section(ThreadDetailCopy.approvalStepsDone(locale)) {
                    ThreadFeedScrollBox(maxHeight: 120) {
                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(Array(approval.completedSteps.enumerated()), id: \.offset) { _, step in
                                HStack(alignment: .firstTextBaseline, spacing: 8) {
                                    code(step.path)
                                    Text(verbatim: step.status).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                                }
                                .accessibilityElement(children: .combine)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
    }

    private func section(_ title: String, @ViewBuilder content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(GoatTokens.Typography.caption.weight(.medium)).foregroundStyle(palette.foregroundMuted.color)
            content()
        }
    }

    private func code(_ text: String, weight: Font.Weight = .regular) -> some View {
        Text(verbatim: text)
            .font(GoatTokens.Typography.caption.monospaced().weight(weight))
            .foregroundStyle(palette.foreground.color)
            .textSelection(.enabled)
    }
}
