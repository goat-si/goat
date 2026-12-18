import Foundation

public struct InboxBucketSection: Identifiable, Sendable, Equatable {
    public let bucket: InboxPriorityBucket
    public let items: [InboxDecisionItem]

    public var id: InboxPriorityBucket { bucket }

    public init(bucket: InboxPriorityBucket, items: [InboxDecisionItem]) {
        self.bucket = bucket
        self.items = items
    }
}

public enum InboxFilterSelection: Hashable, Sendable {
    case allBuckets
    case bucket(InboxPriorityBucket)

    public var title: String {
        switch self {
        case .allBuckets:
            return "All"
        case .bucket(let bucket):
            return bucket.rawValue
        }
    }
}
