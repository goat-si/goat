import SwiftUI

/// Where a message sits in a group of messages by one author.
public enum GoatBotGroupPosition: Sendable, Equatable, Hashable {
    case single
    case first
    case middle
    case last

    /// RN goatBotRowGap (GoatBotMessageParts.tsx:32-33).
    public var rowGap: CGFloat { self == .single || self == .first ? 16 : 4 }

    /// Time captions sit under the last or single message of a group (GoatBotMessageParts.tsx:214-216).
    public var showsTime: Bool { self == .single || self == .last }
}
