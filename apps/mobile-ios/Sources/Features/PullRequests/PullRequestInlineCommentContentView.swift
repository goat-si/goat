import SwiftUI

/// Non-ScrollView inline comment sheet content for `ImageRenderer` headless snapshots.
public struct PullRequestInlineCommentContentView: View {
    @Environment(\.goatPalette) private var palette
    public let number: Int
    public let path: String
    public let position: ReviewPosition
    public let code: String
    public let bodyText: String
    public let isEditing: Bool
    public let isStale: Bool
    public let isBusy: Bool
    public let onDelete: (() -> Void)?
    public let onSave: (() -> Void)?

    public init(
        number: Int,
        path: String,
        position: ReviewPosition,
        code: String,
        bodyText: String,
        isEditing: Bool = false,
        isStale: Bool = false,
        isBusy: Bool = false,
        onDelete: (() -> Void)? = nil,
        onSave: (() -> Void)? = nil
    ) {
        self.number = number
        self.path = path
        self.position = position
        self.code = code
        self.bodyText = bodyText
        self.isEditing = isEditing
        self.isStale = isStale
        self.isBusy = isBusy
        self.onDelete = onDelete
        self.onSave = onSave
    }

    public var body: some View {
        let canSave = !bodyText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !isStale && !isBusy
        return VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            VStack(alignment: .leading, spacing: 2) {
                Text(PRReviewRules.inlineCommentTitle(isEditing: isEditing))
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(PRReviewRules.inlineCommentSubtitle(number: number, position: position))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            VStack(alignment: .leading, spacing: 6) {
                Text(path).font(GoatTokens.Typography.mono).foregroundStyle(palette.foregroundMuted.color)
                Text(code).font(GoatTokens.Typography.mono).foregroundStyle(palette.foreground.color).frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))

            Text(bodyText.isEmpty ? PRReviewRules.inlineCommentPlaceholder : bodyText)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(bodyText.isEmpty ? palette.foregroundMuted.color : palette.foreground.color)
                .frame(maxWidth: .infinity, minHeight: 108, alignment: .topLeading)
                .padding(12)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))

            Text(PRReviewRules.inlineCommentPrivacyNote)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            if isStale {
                Text(PRReviewRules.inlineCommentStaleMessage)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
            }
            if isEditing {
                GoatSecondaryButton(PRReviewRules.deleteDraftTitle, isDestructive: true, isDisabled: isBusy) {
                    onDelete?()
                }
            }
            GoatPrimaryButton(PRReviewRules.saveTitle(isBusy: isBusy), isFullWidth: true, isDisabled: !canSave) {
                onSave?()
            }
        }
        .padding(GoatTokens.Layout.screenHorizontalPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.sheet.color)
    }
}
