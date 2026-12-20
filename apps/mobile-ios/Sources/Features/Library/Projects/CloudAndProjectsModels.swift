import Foundation

// Wave 12C shared value used by cloud, projects, QR approval and incoming share.

public struct UserVisibleAlert: Sendable, Equatable {
    public var title: String
    public var message: String

    public init(title: String, message: String) {
        self.title = title
        self.message = message
    }
}
