import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadsPreferencesTests: XCTestCase {
    private func freshDefaults() -> UserDefaults {
        let name = "threads-prefs-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        return defaults
    }

    func testDefaultsMatchRNShelfPreferences() {
        let store = ThreadListPreferencesStore(defaults: freshDefaults())
        XCTAssertEqual(store.shelves, ThreadListShelfPreferences(
            workingShelfEnabled: true, workingShelfExpanded: false, snoozedShelfExpanded: false, settledShelfExpanded: false))
        XCTAssertNil(store.environmentId)
        XCTAssertNil(store.projectKey)
    }

    func testFiltersAndShelvesSurviveANewStoreLikeARelaunch() throws {
        let defaults = freshDefaults()
        let store = ThreadListPreferencesStore(defaults: defaults)
        store.projectKey = "goat"
        store.environmentId = "mac-studio"
        store.toggle(.settled)
        store.toggle(.snoozed)
        store.toggle(.snoozed)
        let relaunched = ThreadListPreferencesStore(defaults: defaults)
        XCTAssertEqual(relaunched.projectKey, "goat")
        XCTAssertEqual(relaunched.environmentId, "mac-studio")
        XCTAssertTrue(relaunched.shelves.settledShelfExpanded)
        XCTAssertFalse(relaunched.shelves.snoozedShelfExpanded)

        let data = try XCTUnwrap(defaults.data(forKey: ThreadListPreferencesStore.storageKey))
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(json["threadListSettledShelfExpanded"] as? Bool, true)
        let filters = try XCTUnwrap(json["threadListFilters"] as? [String: Any])
        XCTAssertEqual(filters["projectKey"] as? String, "goat")
        XCTAssertEqual(filters["environmentId"] as? String, "mac-studio")
    }

    func testWorkingShelfSettingIsReadFromStoredPreferences() throws {
        let defaults = freshDefaults()
        let json = #"{"workingShelfEnabled":false}"#.data(using: .utf8)!
        defaults.set(json, forKey: ThreadListPreferencesStore.storageKey)
        XCTAssertFalse(ThreadListPreferencesStore(defaults: defaults).shelves.workingShelfEnabled)
    }

    func testTerminalsSelectionIsSessionStateOnly() {
        let store = ThreadsTabFilterStore()
        XCTAssertEqual(store.selection, .all)
        store.selection = .terminals
        XCTAssertTrue(store.showsTerminals)
        XCTAssertEqual(ThreadsTabFilterStore().selection, .all)
    }
}
