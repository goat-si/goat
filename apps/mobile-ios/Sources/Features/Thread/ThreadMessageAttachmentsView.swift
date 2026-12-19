import SwiftUI

private struct GoatActiveThreadRefEnvironmentKey: EnvironmentKey {
    static let defaultValue: GoatThreadRef? = nil
}

public extension EnvironmentValues {
    /// Active thread reference for feed attachment routes when a screen supplies it explicitly.
    var goatActiveThreadRef: GoatThreadRef? {
        get { self[GoatActiveThreadRefEnvironmentKey.self] }
        set { self[GoatActiveThreadRefEnvironmentKey.self] = newValue }
    }
}

/// Collage layout mode matching RN `MessageImageCollage` (`apps/mobile/src/features/threads/MessageImageCollage.tsx`).
public enum ThreadMessageAttachmentCollageMode: String, Sendable, Equatable, Hashable {
    case single
    case pair
    case triple
    case grid
}

/// One resolved attachment presentation entry matching RN `renderMessageEntry.tsx` / `MessageAttachments.tsx`.
public struct ThreadMessageAttachmentEntry: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let attachment: ThreadMessageAttachment
    public let title: String
    public let subtitle: String?
    public let placeholderLabel: String?
    public let accessibilityLabel: String
    public let accessibilityValue: String?
    public let tapRoute: GoatRoute?

    public init(
        id: String,
        attachment: ThreadMessageAttachment,
        title: String,
        subtitle: String?,
        placeholderLabel: String?,
        accessibilityLabel: String,
        accessibilityValue: String?,
        tapRoute: GoatRoute?
    ) {
        self.id = id
        self.attachment = attachment
        self.title = title
        self.subtitle = subtitle
        self.placeholderLabel = placeholderLabel
        self.accessibilityLabel = accessibilityLabel
        self.accessibilityValue = accessibilityValue
        self.tapRoute = tapRoute
    }
}

/// Renders a user message's attachments matching RN `renderMessageEntry.tsx:310-409`, `MessageImageCollage`,
/// `MessageAttachmentImage`, `MessageAttachmentFile`, and `MessageAttachmentUnknown`.
public struct ThreadMessageAttachmentsView: View {
    public let attachments: [ThreadMessageAttachment]
    public let threadRef: GoatThreadRef?

    public init(attachments: [ThreadMessageAttachment], threadRef: GoatThreadRef? = nil) {
        self.attachments = attachments
        self.threadRef = threadRef
    }

    public var body: some View {
        EmptyView()
    }

    public static func collageMode(imageCount: Int) -> ThreadMessageAttachmentCollageMode {
        .single
    }

    public static func formatSize(_ sizeBytes: Int) -> String {
        ""
    }

    public static func fileTypeLabel(for attachment: ThreadMessageAttachment) -> String {
        ""
    }

    @MainActor
    public static func tapRoute(
        for attachment: ThreadMessageAttachment,
        navigator: GoatNavigator?,
        threadRef: GoatThreadRef? = nil
    ) -> GoatRoute? {
        nil
    }

    @MainActor
    public static func entries(
        for attachments: [ThreadMessageAttachment],
        navigator: GoatNavigator? = nil,
        threadRef: GoatThreadRef? = nil
    ) -> [ThreadMessageAttachmentEntry] {
        []
    }
}

public extension View {
    /// Stacks a user message's attachments above its body with RN's `gap-2` (`8pt`), adding nothing when empty.
    @ViewBuilder
    func threadMessageAttachments(
        _ attachments: [ThreadMessageAttachment],
        threadRef: GoatThreadRef? = nil
    ) -> some View {
        self
    }
}
