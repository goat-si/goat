import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// Result of classifying and sanitizing a thread message body for `ThreadMessageCardView`.
enum ThreadMessageClassificationResult: Sendable, Equatable {
    case remoteReports(ThreadRemoteReportsMessage)
    case prWatch(ThreadPrWatchWake)
    case boardWake(ThreadBoardWakePresentation)
    case automation(ThreadFoldedPromptPresentation)
    case internalDelivery(ThreadInternalDeliveryPresentation)
    case standard(sanitizedBody: String)
}

/// Bounded `@MainActor` LRU cache for `ThreadMessageCardView` message classification & protocol-tag
/// sanitization so 120Hz `LazyVStack` scroll-in never re-runs XML/regex parsers or allocates
/// lowercased copies of multi-kilobyte assistant markdown bodies.
@MainActor
final class ThreadMessageClassificationCache {
    struct Key: Hashable, Sendable {
        let messageID: String
        let role: ThreadMessageRole
        let body: String
        let localeCode: String
        let inputAttribution: ThreadInputAttribution?
        let scheduledTaskId: String?
        let taskTitle: String?
        let senderThreadID: String?
        let senderBot: CrossThreadBot?
    }

    static let shared = ThreadMessageClassificationCache(capacity: 512)

    private let capacity: Int
    private var storage: [Key: (value: ThreadMessageClassificationResult, stamp: UInt64)] = [:]
    private var accessClock: UInt64 = 0
    private var hits: Int = 0
    private var misses: Int = 0
    private var observerTokens: [CacheNotificationToken] = []

    init(capacity: Int = 512) {
        self.capacity = max(32, capacity)
        #if canImport(UIKit)
        let memToken = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.trimMemory()
            }
        }
        observerTokens.append(CacheNotificationToken(memToken))
        #endif
        let trimToken = NotificationCenter.default.addObserver(
            forName: .goatVolatileCachesShouldTrim,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.trimMemory()
            }
        }
        observerTokens.append(CacheNotificationToken(trimToken))
    }

    func classify(
        message: ThreadMessageItem,
        locale: Locale = GoatL10n.activeLocale,
        taskTitle: String? = nil,
        senderBot: CrossThreadBot? = nil
    ) -> ThreadMessageClassificationResult {
        let localeCode = message.role == .system ? GoatSupportedLocale.resolve(from: locale).rawValue : ""
        let key = Key(
            messageID: message.id,
            role: message.role,
            body: message.body,
            localeCode: localeCode,
            inputAttribution: message.inputAttribution,
            scheduledTaskId: message.scheduledTaskId,
            taskTitle: taskTitle,
            senderThreadID: message.senderThreadID,
            senderBot: senderBot
        )
        if let entry = storage[key] {
            hits += 1
            accessClock &+= 1
            storage[key] = (value: entry.value, stamp: accessClock)
            return entry.value
        }

        misses += 1
        let computed = Self.computeClassification(message: message, locale: locale, taskTitle: taskTitle, senderBot: senderBot)
        accessClock &+= 1
        storage[key] = (value: computed, stamp: accessClock)
        if storage.count > capacity, let evicted = storage.min(by: { $0.value.stamp < $1.value.stamp })?.key {
            storage.removeValue(forKey: evicted)
        }
        return computed
    }

    func stats() -> (hits: Int, misses: Int, count: Int) {
        (hits, misses, storage.count)
    }

    func reset() {
        storage.removeAll()
        accessClock = 0
        hits = 0
        misses = 0
    }

    func trimMemory() {
        storage.removeAll()
    }

    private static func computeClassification(
        message: ThreadMessageItem,
        locale: Locale,
        taskTitle: String?,
        senderBot: CrossThreadBot?
    ) -> ThreadMessageClassificationResult {
        let body = message.body
        let role = message.role

        if (role == .system || role == .user),
           body.contains("<remote_reports>"),
           let remoteReports = ThreadRemoteReportsParser.parse(body)
        {
            return .remoteReports(remoteReports)
        }

        if role == .system {
            if (body.contains("pull request") || body.contains("Pull request")),
               let prWatch = ThreadPrWatchParser.parse(body)
            {
                return .prWatch(prWatch)
            }
            if body.contains("[board wake] "),
               let boardWake = ThreadBoardWakeParser.parse(body, locale: locale)
            {
                return .boardWake(boardWake)
            }
        }

        if let automation = ThreadAutomationMessageClassifier.classifyAutomation(
            message: message,
            taskTitle: taskTitle
        ) {
            return .automation(automation)
        }

        if role == .system || message.inputAttribution == .agent,
           mayBeInternalDelivery(body),
           let delivery = ThreadInternalDeliveryClassifier.classify(message: message, locale: locale, senderBot: senderBot)
        {
            return .internalDelivery(delivery)
        }

        if message.inputAttribution == .agent,
           let delivery = ThreadAutomationMessageClassifier.classifyAgentDelivery(message: message, senderBot: senderBot)
        {
            return .internalDelivery(delivery)
        }

        let sanitizedBody = (role == .assistant || role == .system)
            ? ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(body)
            : body
        return .standard(sanitizedBody: sanitizedBody)
    }

    /// Cheap O(1)-allocation token pre-check before invoking `ThreadInternalDeliveryClassifier` regexes.
    private static func mayBeInternalDelivery(_ body: String) -> Bool {
        body.contains("[GOAT")
            || ThreadChildWakeParser.mayStartWithHeader(body)
            || body.contains("<remote_reports>")
            || body.contains("Decision ")
            || body.contains("<goat_skill")
            || body.contains("→")
            || body.contains("[board wake]")
            || body.contains("pull request")
            || body.contains("Pull request")
    }
}

/// Auto-removing NotificationCenter observer wrapper compatible with Swift 6 nonisolated `deinit`.
final class CacheNotificationToken: @unchecked Sendable {
    private let token: any NSObjectProtocol
    init(_ token: any NSObjectProtocol) { self.token = token }
    deinit { NotificationCenter.default.removeObserver(token) }
}
