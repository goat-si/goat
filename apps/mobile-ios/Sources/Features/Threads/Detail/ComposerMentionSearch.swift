import SwiftUI

/// Async mention search behind the @ menu (files, threads, and CUA desktop apps): results of the newest
/// query, or its error with Retry. An error is shown as the error, never as an empty result.
@MainActor
@Observable
final class ComposerMentionSearch {
    typealias Sleep = @Sendable (Duration) async throws -> Void

    /// RN `COMPOSER_PATH_SEARCH_DEBOUNCE_MS` (`state/queries.ts:108,524`).
    static let debounceDuration: Duration = .milliseconds(200)

    private(set) var candidates: [ComposerTriggerCandidate] = []
    private(set) var isLoading = false
    private(set) var errorMessage: String?
    private(set) var computerUnavailableReason: String?
    private var lastQuery: String?
    private var lastThreadQuery: String?
    private var lastFetchApps = false
    private var generation: UInt64 = 0
    @ObservationIgnored private let debounceDuration: Duration
    @ObservationIgnored private let sleep: Sleep
    @ObservationIgnored private let search: @Sendable (String) async throws -> [FileSearchMatchItem]
    @ObservationIgnored private let searchThreads: (@Sendable (String) async throws -> [ThreadSummary])?
    @ObservationIgnored private let fetchApps: (@Sendable () async throws -> ComposerDesktopAppsResult)?
    @ObservationIgnored private let fetchCuaAvailability: (@Sendable () async -> ComposerComputerUseAvailability)?
    @ObservationIgnored private let excludingThreadID: @MainActor () -> String?

    init(
        debounceDuration: Duration = ComposerMentionSearch.debounceDuration,
        sleep: @escaping Sleep = { try await Task.sleep(for: $0) },
        search: @escaping @Sendable (String) async throws -> [FileSearchMatchItem],
        searchThreads: (@Sendable (String) async throws -> [ThreadSummary])? = nil,
        fetchApps: (@Sendable () async throws -> ComposerDesktopAppsResult)? = nil,
        fetchCuaAvailability: (@Sendable () async -> ComposerComputerUseAvailability)? = nil,
        excludingThreadID: String? = nil
    ) {
        self.debounceDuration = debounceDuration
        self.sleep = sleep
        self.search = search
        self.searchThreads = searchThreads
        self.fetchApps = fetchApps
        self.fetchCuaAvailability = fetchCuaAvailability
        self.excludingThreadID = { excludingThreadID }
    }

    init(
        debounceDuration: Duration = ComposerMentionSearch.debounceDuration,
        sleep: @escaping Sleep = { try await Task.sleep(for: $0) },
        search: @escaping @Sendable (String) async throws -> [FileSearchMatchItem],
        searchThreads: (@Sendable (String) async throws -> [ThreadSummary])? = nil,
        fetchApps: (@Sendable () async throws -> ComposerDesktopAppsResult)? = nil,
        fetchCuaAvailability: (@Sendable () async -> ComposerComputerUseAvailability)? = nil,
        excludingThreadIDProvider: @escaping @MainActor () -> String?
    ) {
        self.debounceDuration = debounceDuration
        self.sleep = sleep
        self.search = search
        self.searchThreads = searchThreads
        self.fetchApps = fetchApps
        self.fetchCuaAvailability = fetchCuaAvailability
        self.excludingThreadID = excludingThreadIDProvider
    }

    var canRetry: Bool {
        errorMessage != nil && (lastQuery != nil || lastThreadQuery != nil || lastFetchApps)
    }

    /// Refreshes host CUA availability (backed by `ComputerUseAvailabilityCache`'s 30s TTL so
    /// Settings changes and offline recoveries are picked up without latching permanently).
    func refreshComputerUseAvailability() async {
        guard let fetchCuaAvailability else { return }
        let availability = await fetchCuaAvailability()
        computerUnavailableReason = availability.isAvailable ? nil : availability.unavailableReason
    }

    func reset() {
        generation &+= 1
        candidates = []
        errorMessage = nil
        isLoading = false
        computerUnavailableReason = nil
        lastQuery = nil
        lastThreadQuery = nil
        lastFetchApps = false
    }

    func load(_ query: String?) async {
        await runLoad(fileQuery: query, threadQuery: nil, fetchApps: false, debounce: true)
    }

    func load(fileQuery: String?, threadQuery: String?, fetchApps: Bool = false) async {
        await runLoad(fileQuery: fileQuery, threadQuery: threadQuery, fetchApps: fetchApps, debounce: true)
    }

    func retry() async {
        await runLoad(fileQuery: lastQuery, threadQuery: lastThreadQuery, fetchApps: lastFetchApps, debounce: false)
    }

    private func runLoad(fileQuery: String?, threadQuery: String?, fetchApps shouldFetchApps: Bool, debounce: Bool) async {
        generation &+= 1
        let current = generation
        lastQuery = fileQuery
        lastThreadQuery = threadQuery
        lastFetchApps = shouldFetchApps
        candidates = []
        errorMessage = nil
        let effectiveThreadQuery = searchThreads != nil ? threadQuery : nil
        let effectiveFetchApps = shouldFetchApps && fetchApps != nil
        guard fileQuery != nil || effectiveThreadQuery != nil || effectiveFetchApps else {
            isLoading = false
            return
        }
        isLoading = true
        defer {
            if current == generation {
                isLoading = false
            }
        }
        do {
            if debounce, debounceDuration > .zero {
                try await sleep(debounceDuration)
                guard current == generation, !Task.isCancelled else { return }
            }

            let fileClosure = search
            let threadClosure = searchThreads
            let appsClosure = fetchApps
            let excludeID = excludingThreadID()

            async let fileOutcome: Result<[FileSearchMatchItem], any Error>? = {
                guard let fileQuery else { return nil }
                do { return .success(try await fileClosure(fileQuery)) }
                catch { return .failure(error) }
            }()
            async let threadOutcome: Result<[ThreadSummary], any Error>? = {
                guard let effectiveThreadQuery, let threadClosure else { return nil }
                do { return .success(try await threadClosure(effectiveThreadQuery)) }
                catch { return .failure(error) }
            }()
            async let appsOutcome: Result<ComposerDesktopAppsResult, any Error>? = {
                guard effectiveFetchApps, let appsClosure else { return nil }
                do { return .success(try await appsClosure()) }
                catch { return .failure(error) }
            }()

            let (filesRes, threadsRes, appsRes) = await (fileOutcome, threadOutcome, appsOutcome)
            guard current == generation, !Task.isCancelled else { return }

            var combined: [ComposerTriggerCandidate] = []
            var firstError: (any Error)?
            var anySourceSucceeded = false

            if let filesRes {
                switch filesRes {
                case .success(let matches):
                    anySourceSucceeded = true
                    combined.append(contentsOf: ComposerMentionSource.fileCandidates(matches))
                case .failure(let error):
                    if error is CancellationError { return }
                    firstError = firstError ?? error
                    GoatCoreLog.warning("ComposerMentionSearch file lookup failed: \(error.localizedDescription)")
                }
            }
            if let threadsRes {
                switch threadsRes {
                case .success(let threads):
                    anySourceSucceeded = true
                    combined.append(contentsOf: ComposerMentionSource.threadCandidates(
                        threads,
                        excludingThreadID: excludeID
                    ))
                case .failure(let error):
                    if error is CancellationError { return }
                    firstError = firstError ?? error
                    GoatCoreLog.warning("ComposerMentionSearch thread lookup failed: \(error.localizedDescription)")
                }
            }
            if let appsRes {
                switch appsRes {
                case .success(let appsResult):
                    anySourceSucceeded = true
                    if let reason = appsResult.unavailableReason {
                        if !appsResult.computerUseEnabled {
                            computerUnavailableReason = reason
                        }
                        if (!appsResult.computerUseEnabled || appsResult.apps.isEmpty) && fileQuery == nil && effectiveThreadQuery == nil {
                            errorMessage = reason
                        }
                    }
                    if appsResult.computerUseEnabled {
                        combined.append(contentsOf: ComposerMentionSource.appCandidates(appsResult.apps))
                    }
                case .failure(let error):
                    if error is CancellationError { return }
                    firstError = firstError ?? error
                    GoatCoreLog.warning("ComposerMentionSearch desktop-app lookup failed: \(error.localizedDescription)")
                }
            }

            candidates = combined
            if errorMessage == nil, let firstError, (!anySourceSucceeded || (fileQuery != nil && effectiveThreadQuery == nil && !effectiveFetchApps)) {
                errorMessage = firstError.localizedDescription
            }
        } catch is CancellationError {
            return
        } catch {
            guard current == generation, !Task.isCancelled else { return }
            errorMessage = error.localizedDescription
        }
    }

    func emptyMessage(for trigger: ComposerTrigger) -> String {
        errorMessage ?? composerTriggerEmptyMessage(kind: trigger.kind, isLoading: isLoading, query: trigger.query)
    }
}
