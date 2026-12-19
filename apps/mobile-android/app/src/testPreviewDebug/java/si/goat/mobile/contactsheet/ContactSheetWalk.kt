package si.goat.mobile.contactsheet

/** One step of the contact-sheet walk: drive the UI, then capture with the given name. */
internal typealias WalkStep = (ui: ComposeWindowDriver, shot: (String) -> Unit, back: () -> Unit) -> Unit

private const val MODEL_CHIP = "Model Claude Sonnet 4, Effort High. Change model and effort"

/**
 * The walk through every reachable screen. Order matters: each step starts where the previous one
 * left the app. Labels are the user-visible ones on the preview fixtures.
 */
internal val WALK: List<WalkStep> = listOf(
    { ui, shot, _ -> ui.click("Bots"); ui.click("Threads"); ui.assertShows("Load older threads"); shot("01-threads") },
    { ui, shot, _ -> ui.click("M3-B Android 4-screen interactive MVP"); ui.assertShows("Open Files"); shot("09-thread") },
    { ui, shot, _ -> ui.click(MODEL_CHIP); ui.assertShows("Effort"); shot("12-model-picker") },
    { ui, shot, _ -> ui.dismissTopmost(); ui.click("Add attachment"); ui.assertShows("Attach context"); shot("13-attachment-picker") },
    { ui, shot, _ -> ui.dismissTopmost(); ui.click("Open Files"); ui.assertShows("Search workspace files"); shot("10-thread-files") },
    { ui, shot, _ -> ui.click("Back"); ui.click("Open Terminal"); ui.assertShows("Command or Enter"); shot("11-thread-terminal") },
    { ui, _, back -> ui.click("Back"); back(); ui.assertShows("Load older threads") },
    { ui, shot, _ -> ui.click("Bots"); ui.assertShows("Android Release Bot"); shot("02-bots") },
    { ui, shot, _ -> ui.click("Inbox"); ui.assertShows("Approve preview release build check"); shot("03-inbox") },
    { ui, shot, _ -> ui.click("Library"); ui.assertShows("Memory"); shot("04-library") },
    { ui, shot, _ -> ui.click("Threads"); ui.click("M3-B Android 4-screen interactive MVP"); ui.click("Open PRs"); ui.assertShows("fix(relay): tighten reconnect backoff jitter"); shot("05-pull-requests") },
    { ui, shot, _ -> ui.click("#6436"); ui.assertShows("Inspect Diff (18 files)"); shot("06-pull-request-detail") },
    { ui, shot, _ -> ui.click("Inspect Diff (18 files)"); ui.assertShows("Changed files"); shot("07-diff-viewer") },
    { ui, shot, back -> back(); back(); ui.click("Archived"); ui.assertShows("Legacy SecureStore AES-GCM key verification"); shot("08-archive") },
    // RN titles the pairing page Change machine when a hub is saved.
    { ui, shot, _ -> ui.click("Account and connections"); ui.assertShows("Change machine"); shot("14-pairing") },
    // With the Settings list registered, RN openSettings puts the page above it (settings-navigation.ts:73-92),
    // so Back returns to the Settings list first, then to the threads.
    { ui, shot, back -> back(); ui.assertShows("Search settings"); shot("15-settings") },
    { ui, _, back -> back(); ui.assertShows("Load older threads") },
)
