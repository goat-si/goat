package si.goat.mobile.contactsheet

/** One step of the contact-sheet walk: drive the UI, then capture with the given name. */
internal typealias WalkStep = (ui: ComposeWindowDriver, shot: (String) -> Unit, back: () -> Unit) -> Unit

private const val MODEL_CHIP = "Model Claude Sonnet 4, Effort High. Change model and effort"

/**
 * The walk through every reachable screen. Order matters: each step starts where the previous one
 * left the app. Labels are the user-visible ones on the preview fixtures.
 */
internal val WALK: List<WalkStep> = listOf(
    // The app opens on Bots (RN workspace-tabs-state.ts:51); the walk starts from Threads.
    { ui, shot, _ -> ui.click("Threads"); ui.assertShows("Load older threads"); shot("01-threads") },
    { ui, shot, _ -> ui.click("M3-B Android 4-screen interactive MVP"); ui.assertShows("Open Files"); shot("09-thread") },
    { ui, shot, _ -> ui.click(MODEL_CHIP); ui.assertShows("Effort"); shot("12-model-picker") },
    // The + menu's popup is in semantics at once but draws transparent until its enter animation has run frames;
    // a shot taken right away equalled 09-thread. Settling first captures the open menu.
    { ui, shot, _ ->
        // The composer's + is the lower of the two "Add attachment" buttons (the question card has the other).
        ui.dismissTopmost(); ui.click("Add attachment", occurrence = 1); ui.assertShows("Persistence mode"); ui.settle(3_000)
        shot("13-attachment-picker")
    },
    { ui, shot, _ ->
        // RN QuestionAttachments: the open question card's + menu (Photo Library, Take Photo, Choose Files).
        ui.dismissTopmost(); ui.settle(); ui.click("Add attachment", occurrence = 0); ui.assertShows("Choose Files")
        ui.settle(3_000)
        shot("13-question-attachment-picker")
    },
    { ui, shot, _ -> ui.dismissTopmost(); ui.click("Open Files"); ui.assertShows("Search workspace files"); shot("10-thread-files") },
    { ui, shot, _ -> ui.click("Back"); ui.click("Open Terminal"); ui.assertShows("Command or Enter"); shot("11-thread-terminal") },
    { ui, _, back -> ui.click("Back"); back(); ui.assertShows("Load older threads") },
    { ui, shot, _ -> ui.click("Bots"); ui.assertShows("Android Release Bot"); shot("02-bots") },
    { ui, shot, _ -> ui.click("Inbox, 2 waiting"); ui.assertShows("Approve preview release build check"); shot("03-inbox") },
    { ui, shot, _ -> ui.click("Library"); ui.assertShows("Workspace library"); shot("04-library") },
    { ui, shot, _ -> ui.click("Pull Requests"); ui.assertShows("All PRs"); shot("05-pull-requests") },
    { ui, shot, _ -> ui.click("Android inline review and decisions"); ui.assertShows("Overview"); shot("06-pull-request-detail") },
    { ui, shot, _ -> ui.click("Activity"); ui.assertShows("Could the word diff skip whitespace-only changes?"); shot("07-pull-request-activity") },
    // RN's Library has no Archive section, so the walk no longer opens the Threads archive from it (pass-3 N1-03).
    { ui, _, back -> back(); back(); ui.assertShows("Workspace library") },
    { ui, shot, _ -> ui.click("Account menu"); ui.assertShows("Paired hosts"); ui.assertShows("Pull requests"); ui.assertShows("Pair a machine"); shot("14-account-menu") },
    // Pair a machine opens lane A5's Add Environment. The demo has a saved hub, so RN titles the pairing page
    // "Change machine" (connectHubIntent.ts:6-16).
    { ui, shot, _ -> ui.click("Pair a machine"); ui.assertShows("Change machine"); shot("15-pairing") },
    // With the Settings list registered, RN openSettings puts the page above it (settings-navigation.ts:73-92),
    // so Back returns to the Settings list first, then to the Library.
    { ui, shot, back -> back(); ui.assertShows("Search settings"); shot("16-settings") },
    { ui, _, back -> back(); ui.assertShows("Workspace library") },
)


