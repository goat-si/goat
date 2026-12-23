import SwiftUI

/// The Inbox and a bot chat have no secret fields. The thread checks the site and the connection, so a value is typed only there.
struct SecretInboxThreadNote: View {
    @Environment(\.goatPalette) private var palette
    let openThread: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(SecretVaultL10n.openThreadToAnswer())
                .goatScaledFont(size: 13)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            SecretPillButton(title: SecretVaultL10n.pick("스레드에서 열기", "Open in thread"), isPrimary: true, fillsWidth: true, action: openThread)
        }
    }
}
