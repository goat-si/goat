package si.goat.mobile.ui.adaptive.shortcuts

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.features.adaptive.shortcuts.RecentThreadShortcut
import si.goat.mobile.features.adaptive.shortcuts.activeThreadShortcut
import si.goat.mobile.features.adaptive.shortcuts.buildShortcutActions
import si.goat.mobile.features.adaptive.shortcuts.openLauncherShortcut
import si.goat.mobile.features.adaptive.shortcuts.shortcutHref
import si.goat.mobile.features.adaptive.shortcuts.threadShortcutHref

/**
 * Unit tests porting `apps/mobile/src/features/shortcuts/appShortcuts.test.ts` plus native
 * navigator integration (`openLauncherShortcut`, `activeThreadShortcut`).
 */
class LauncherShortcutsTest {

    private fun thread(suffix: String, title: String = "Thread $suffix"): RecentThreadShortcut =
        RecentThreadShortcut(
            environmentId = "env-$suffix",
            threadId = "thread-$suffix",
            title = title,
        )

    private fun summary(
        id: String,
        title: String,
        environmentId: String = "",
    ): ThreadSummary = ThreadSummary(
        id = id,
        title = title,
        projectName = "goat",
        environmentName = "Mac Studio",
        updatedRelativeLabel = "1m",
        environmentId = environmentId,
    )

    private fun navigator(vararg missing: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries
            .filter { it !in missing }
            .forEach { registry.register(it) { } }
        return GoatNavigator(
            state = GoatNavigationState(),
            registry = registry,
            onUnregisteredRoute = { },
        )
    }

    @Test
    fun launcherShortcutIdsCannotCollideAcrossDifferentEnvThreadPairs() {
        val a = buildShortcutActions(
            listOf(RecentThreadShortcut(environmentId = "a-b", threadId = "c", title = "x")),
            includeNewTask = true,
            includeThreads = true,
        )
        val b = buildShortcutActions(
            listOf(RecentThreadShortcut(environmentId = "a", threadId = "b-c", title = "x")),
            includeNewTask = true,
            includeThreads = true,
        )
        assertNotEquals(a[1].id, b[1].id)

        val c = buildShortcutActions(
            listOf(RecentThreadShortcut(environmentId = "a/b", threadId = "c", title = "x")),
            includeNewTask = true,
            includeThreads = true,
        )
        val d = buildShortcutActions(
            listOf(RecentThreadShortcut(environmentId = "a", threadId = "b/c", title = "x")),
            includeNewTask = true,
            includeThreads = true,
        )
        assertNotEquals(c[1].id, d[1].id)
    }

    @Test
    fun threadShortcutHrefMatchesJsEncodeUriComponent() {
        val unescapedMarks = RecentThreadShortcut(
            environmentId = "AZaz09-_.!~*'()",
            threadId = "a+b?c#d&e=f%20한글",
            title = "x",
        )
        assertEquals(
            "/threads/AZaz09-_.!~*'()/a%2Bb%3Fc%23d%26e%3Df%2520%ED%95%9C%EA%B8%80",
            threadShortcutHref(unescapedMarks),
        )
    }

    @Test
    fun shortcutHrefAcceptsExactlyAllowlistedDestinations() {
        assertEquals("/new", shortcutHref("/new"))
        assertEquals("/threads/env-1/thread-2", shortcutHref("/threads/env-1/thread-2"))
        assertEquals("/threads/env%201/thread%2F2", shortcutHref("/threads/env%201/thread%2F2"))
    }

    @Test
    fun shortcutHrefRejectsEverythingElse() {
        val invalid = listOf(
            null,
            "",
            "https://evil.example",
            "//evil.example",
            "/settings",
            "/threads/only-one-segment",
            "/threads/a/b/c",
            "/threads//x",
            "/threads/a/b?x=1",
            "/threads/a/b#frag",
            "/new/extra",
            "new",
        )
        for (href in invalid) {
            assertNull("Expected null for '$href'", shortcutHref(href))
        }
    }

    @Test
    fun activeThreadShortcutHandlesMalformedAndNonExistingRoutesSafely() {
        val threads = listOf(
            summary(id = "thread-1", title = "Build fix", environmentId = "env-1"),
            summary(id = "thread-2", title = "Fallback match", environmentId = ""),
        )

        assertNull(activeThreadShortcut(null, threads))
        assertNull(activeThreadShortcut(GoatRoute.GoatBot(), threads))
        assertNull(activeThreadShortcut(GoatRoute.Settings, threads))
        assertNull(activeThreadShortcut(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft())), threads))
        assertNull(
            activeThreadShortcut(
                GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("", "thread-1"))),
                threads,
            ),
        )
        assertNull(
            activeThreadShortcut(
                GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("   ", "thread-1"))),
                threads,
            ),
        )
        assertNull(
            activeThreadShortcut(
                GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "   "))),
                threads,
            ),
        )

        assertEquals(
            RecentThreadShortcut("env-1", "thread-1", "Build fix"),
            activeThreadShortcut(
                GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "thread-1"))),
                threads,
            ),
        )
        assertEquals(
            RecentThreadShortcut("env-2", "thread-2", "Fallback match"),
            activeThreadShortcut(
                GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-2", "thread-2"))),
                threads,
            ),
        )
        assertEquals(
            RecentThreadShortcut("env-1", "thread-missing", ""),
            activeThreadShortcut(
                GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "thread-missing"))),
                threads,
            ),
        )
    }

    @Test
    fun openLauncherShortcutRoutesAllowlistedHrefsAndRejectsOthers() {
        val nav = navigator()
        assertTrue(nav.openLauncherShortcut("/new"))
        assertEquals(GoatRoute.NewTaskProject(defaultMachine = false), nav.topRoute)

        assertTrue(nav.openLauncherShortcut("/threads/env%201/slack%3A%3AC2"))
        assertEquals(
            GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env 1", "slack::C2"))),
            nav.topRoute,
        )
        assertEquals(WorkspaceTab.THREADS, nav.selectedTab)

        assertFalse(nav.openLauncherShortcut("/settings"))
        assertFalse(nav.openLauncherShortcut("https://evil.example"))
        assertFalse(nav.openLauncherShortcut("/threads/a/b?x=1"))
        assertEquals(
            GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env 1", "slack::C2"))),
            nav.topRoute,
        )

        val unregistered = navigator(GoatRouteName.NewTaskProject, GoatRouteName.Thread)
        assertFalse(unregistered.openLauncherShortcut("/new"))
        assertFalse(unregistered.openLauncherShortcut("/threads/env-1/thread-2"))
        assertTrue(unregistered.stack.isEmpty())
    }
}
