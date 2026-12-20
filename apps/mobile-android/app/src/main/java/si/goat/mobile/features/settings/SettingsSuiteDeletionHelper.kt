package si.goat.mobile.features.settings

import si.goat.mobile.features.settings.account.account

/** Pure state transition for account deletion snapshot responses (extracted to keep SettingsSuiteViewModel <= 600 lines). */
internal fun applyDeletionSnapshot(
    latest: SettingsSuiteUiState,
    snapshot: SettingsSuiteSnapshot,
): SettingsSuiteUiState = when {
    snapshot.account.deleted || (!snapshot.account.signedIn && !snapshot.account.deletionPending && !snapshot.account.deletionInFlight) -> latest.copy(
        loadState = SettingsSuiteLoadState.Loaded(snapshot),
        actionErrorMessage = null,
        statusBannerMessage = "Account deleted.",
        deletionForm = SettingsDeletionForm(),
        deletionCompletions = latest.deletionCompletions + 1,
    )
    snapshot.account.deletionInFlight -> latest.copy(
        loadState = SettingsSuiteLoadState.Loaded(snapshot),
        actionErrorMessage = "Account deletion is still finishing. Checking live status…",
        statusBannerMessage = null,
    )
    else -> latest.copy(
        loadState = SettingsSuiteLoadState.Loaded(snapshot),
        actionErrorMessage = "Could not finish deleting your account. Please try again.",
        statusBannerMessage = null,
    )
}
