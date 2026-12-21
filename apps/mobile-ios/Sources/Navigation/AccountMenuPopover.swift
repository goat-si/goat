import SwiftUI

/// RN `AccountMenuPopover` (`apps/mobile/src/features/workspace/AccountMenuPopover.tsx:214-347`), opened by
/// the account avatar on every tab: a fading overlay with a dimmed backdrop and a `310pt` card under the
/// `52pt` header. The header (initial, GOAT, host status) is not a row. Rows: Account, Paired hosts, Pull
/// requests, Media Studio, Usage | Settings, Pair a machine, each shown once its screen exists. With several
/// machines and none chosen, Media Studio swaps the rows for a machine list with Back.
public struct AccountMenuPopover: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable public var workspace: WorkspaceViewModel

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
    }

    public var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .topLeading) {
                // RN `bg-backdrop`: rgba(0,0,0,0.22) light / rgba(0,0,0,0.48) dark.
                // Sits strictly behind the card (`zIndex(0)`) AND before the card in the AX tree
                // (`accessibilitySortPriority(1)` > card's `0`, matching RN `@e1` bottom backdrop)
                // so VoiceOver / Phone Use hit-testing never reports `target_covered` on menu rows.
                Color.black
                    .opacity(RNWorkspaceSurfaces.isDark(palette) ? 0.48 : 0.22)
                    .ignoresSafeArea()
                    .contentShape(Rectangle())
                    .onTapGesture { workspace.dismissAccountMenu() }
                    .accessibilityLabel(GoatL10n.string(.actionClose, locale: effectiveLocale))
                    .accessibilityAddTraits(.isButton)
                    .accessibilityIdentifier("account-menu-backdrop")
                    .accessibilitySortPriority(1)
                    .zIndex(0)

                card
                    .frame(maxWidth: 310, alignment: .leading)
                    // RN: paddingTop = max(safe top, 16) + 52, measured from the screen edge.
                    .padding(.top, max(proxy.safeAreaInsets.top, 16) + 52 - proxy.safeAreaInsets.top)
                    .padding(.horizontal, 16)
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("account-menu-card")
                    .accessibilitySortPriority(0)
                    .zIndex(1)
            }
        }
        // One modal container holding the backdrop and the card (RN `accessibilityViewIsModal` on the wrapper,
        // `AccountMenuPopover.tsx:231-232`). Without `.contain` the modal trait lands on the backdrop element
        // alone, and VoiceOver then hides the card's rows as its siblings.
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isModal)
        .accessibilityAction(.escape) { workspace.dismissAccountMenu() }
    }

    private var card: some View {
        let shape = RoundedRectangle(cornerRadius: 24, style: .continuous)
        let items = workspace.accountMenuItems
        return VStack(spacing: 0) {
            header
            hairline
            if workspace.isPickingMediaMachine {
                VStack(spacing: 0) {
                    row(symbol: "chevron.left", title: GoatL10n.string(.actionBack, locale: effectiveLocale), badge: nil) {
                        workspace.isPickingMediaMachine = false
                    }
                    ForEach(workspace.snapshot?.machines ?? []) { machine in
                        row(symbol: "desktopcomputer", title: machine.name.isEmpty ? machine.id : machine.name, badge: nil) {
                            workspace.selectMediaMachine(id: machine.id)
                        }
                    }
                }
                .padding(.vertical, 4)
            } else {
                let primary = items.filter { $0.group == .primary }
                let secondary = items.filter { $0.group == .secondary }
                if !primary.isEmpty {
                    group(primary)
                }
                if !primary.isEmpty && !secondary.isEmpty {
                    hairline
                }
                if !secondary.isEmpty {
                    group(secondary)
                }
            }
        }
        .workspaceFloatingGlass(
            palette,
            in: shape,
            tint: WorkspaceGlassChrome.popoverTint(for: palette),
            hairline: true
        )
    }

    private func group(_ items: [AccountMenuItem]) -> some View {
        VStack(spacing: 0) {
            ForEach(items) { item in
                row(symbol: item.sfSymbol, title: item.localizedTitle(locale: effectiveLocale), badge: workspace.accountMenuBadge(for: item)) {
                    workspace.selectAccountMenuItem(item)
                }
            }
        }
        .padding(.vertical, 4)
    }

    private var header: some View {
        HStack(spacing: 12) {
            Text(String(workspace.accountMenuTitle.prefix(1)).uppercased())
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(palette.primaryForeground.color)
                .frame(width: 40, height: 40)
                .background(palette.primary.color)
                .clipShape(Circle())
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(workspace.accountMenuTitle)
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text(workspace.localizedAccountMenuSubtitle(locale: effectiveLocale))
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
        .accessibilityElement(children: .combine)
    }

    private var hairline: some View {
        Rectangle()
            .fill(palette.border.color)
            .frame(height: GoatTokens.Layout.borderWidth)
    }

    private func row(symbol: String, title: String, badge: String?, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Image(systemName: symbol)
                    .font(.system(size: 19, weight: .regular))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24, height: 24)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Spacer(minLength: 8)
                if let badge {
                    Text(badge)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                }
                Image(systemName: "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .frame(minHeight: 48)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityValue(badge ?? "")
    }
}
