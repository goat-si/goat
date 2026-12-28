package ai.trygoat.bridge.access

import android.text.InputType
import ai.trygoat.bridge.FakeNode
import ai.trygoat.bridge.SCREEN
import ai.trygoat.bridge.notify.ProtectedTextMatcher
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import ai.trygoat.bridge.window
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ScreenTreeExtractorTest {
    private val policy = ScreenPolicy(SensitivePackageGuard("ai.trygoat.bridge") { emptySet() })
    private val extractor = ScreenTreeExtractor(policy, ProtectedTextMatcher(ByteArray(32)))

    private val unhurried = PassDeadline(1) { 0 }

    private fun extract(vararg nodes: UiNode, above: List<UiWindow> = emptyList()): ScreenTree {
        val root = FakeNode(className = "android.widget.FrameLayout", kids = nodes.toList())
        return extractor.extract(ScreenRead(SCREEN, above + window("com.example.notes", root), null), unhurried)
    }

    @Test
    fun allFourPasswordTypesAreHiddenAlsoWithExtraFlags() {
        val types = listOf(
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD,
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD,
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD,
            InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD,
        )
        for (type in types + types.map { it or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS }) {
            val inside = FakeNode(text = "secret", bounds = Bounds(0, 300, 100, 350))
            val node = FakeNode(text = "secret", contentDescription = "secret", inputType = type, isEditable = true, kids = listOf(inside))
            val tree = extract(node)
            val element = tree.elements.single()
            assertTrue(element.isPasswordField)
            assertEquals("password_field", element.role)
            assertNull(element.text)
            assertNull(element.contentDescription)
            assertTrue(node.bounds in tree.hiddenAreas)
        }
        assertFalse(PasswordFields.isPasswordType(InputType.TYPE_CLASS_TEXT))
        // The same variation bits mean something else for numbers.
        assertFalse(PasswordFields.isPasswordType(InputType.TYPE_CLASS_NUMBER or InputType.TYPE_TEXT_VARIATION_PASSWORD))
        assertTrue(extract(FakeNode(text = "secret", isPassword = true)).elements.single().isPasswordField)
    }

    @Test
    fun viewsAnAppMarkedAsSensitiveAreWithheld() {
        val tree = extract(FakeNode(text = "4111", isDataSensitive = true, isClickable = true, kids = listOf(FakeNode(text = "4111"))))
        assertNull(tree.elements.single().text)
        assertEquals(1, tree.hiddenAreas.size)
    }

    @Test
    fun theBottomNavigationSurvivesALongList() {
        val rows = (0 until 600).map { FakeNode(text = "Row $it", bounds = Bounds(0, 100, 1080, 200)) }
        val tab = FakeNode(contentDescription = "Profile", isClickable = true, bounds = Bounds(900, 2250, 1080, 2390))
        val elements = extract(FakeNode(className = "List", isScrollable = true, kids = rows + tab)).elements
        assertEquals(ScreenTreeExtractor.MAX_ELEMENTS, elements.size)
        assertEquals("Profile", elements.last().contentDescription)
        assertEquals("@e1", elements.first().ref)
    }

    @Test
    fun nothingBehindOrInsideTheKeyboardIsListed() {
        val keyboard = window(
            "com.example.keyboard",
            FakeNode(text = "suggestion", isClickable = true, bounds = Bounds(0, 1700, 200, 1800)),
            WindowKind.INPUT_METHOD,
            Bounds(0, 1600, 1080, 2400),
            active = false,
            id = 2,
        )
        val behind = FakeNode(text = "behind", bounds = Bounds(0, 1700, 1080, 1900))
        val crossing = FakeNode(text = "crossing", bounds = Bounds(0, 1500, 1080, 1700))
        val elements = extract(behind, crossing, above = listOf(keyboard)).elements
        assertEquals(listOf("crossing"), elements.map { it.text })
        assertEquals(1600, elements.single().bounds.bottom)
    }

    @Test
    fun aFloatingKeyboardHidesOnlyItself() {
        val floating = Bounds(100, 900, 700, 1400)
        val keyboard = window("com.example.keyboard", kind = WindowKind.INPUT_METHOD, bounds = floating, active = false, id = 2)
        val tree = extract(FakeNode(text = "Code 482913", bounds = Bounds(0, 1800, 1080, 1900)), above = listOf(keyboard))
        assertEquals("Code " + ProtectedTextMatcher.MASK, tree.elements.single().text)
        assertEquals(listOf(floating, Bounds(0, 1800, 1080, 1900)), tree.hiddenAreas)
    }

    @Test
    fun onlySmallImagesWithoutTextAreIcons() {
        fun image(size: Int, description: String? = null) =
            FakeNode(className = "android.widget.ImageView", contentDescription = description, isClickable = true, bounds = Bounds(0, 0, size, size))
        val elements = extract(image(144), image(145), image(144, "Search")).elements
        assertEquals(listOf(true, false, true), elements.map { it.isIconOnly })
    }

    @Test
    fun codesInSeparateElementsAreHidden() {
        val code = FakeNode(text = "482 913", bounds = Bounds(0, 500, 400, 600))
        val tree = extract(FakeNode(text = "Your verification code"), code)
        assertEquals(ProtectedTextMatcher.MASK, tree.elements[1].text)
        assertTrue(code.bounds in tree.hiddenAreas)
        assertEquals(ProtectedTextMatcher.MASK, extract(FakeNode(text = "Enter this code"), code).elements[1].text)
        assertEquals("482 913", extract(code).elements.single().text)
    }

    @Test
    fun guardKnowsProtectedAppsWithoutCatchingOthers() {
        val guard = SensitivePackageGuard("ai.trygoat.bridge") { emptySet() }
        for (name in listOf("viva.republica.toss", "com.example.mybank", "com.foo.authenticator", "com.samsung.android.spay",
            "com.samsung.android.samsungpass", "com.naverfin.payapp", "org.fedorahosted.freeotp", "com.android.vending", "com.google.android.gms")) {
            assertTrue(name, guard.isBlocked(name))
        }
        for (name in listOf("com.example.player", "com.example.notes", "com.google.android.youtube", "com.example.display")) {
            assertFalse(name, guard.isBlocked(name))
        }
    }

    @Test
    fun thePillLeavesTheBandOfATouch() {
        val placement = PillPlacement(SCREEN, 600, 150, 150, 20)
        fun tap(x: Int, y: Int) = TouchPath(x, y, x, y)
        assertEquals(PillEdge.TOP, placement.edgeFor(PillEdge.TOP, tap(540, 1200)))
        assertEquals(PillEdge.BOTTOM, placement.edgeFor(PillEdge.TOP, tap(540, 200)))
        assertEquals(PillEdge.TOP, placement.edgeFor(PillEdge.BOTTOM, tap(540, 2200)))
        assertEquals("beside the pill", PillEdge.TOP, placement.edgeFor(PillEdge.TOP, tap(100, 200)))
        assertEquals("along the side", PillEdge.TOP, placement.edgeFor(PillEdge.TOP, TouchPath(100, 10, 100, 2390)))
        assertEquals("starts in the middle", PillEdge.BOTTOM, placement.edgeFor(PillEdge.TOP, TouchPath(540, 1500, 540, 100)))
        assertNull(placement.edgeFor(PillEdge.TOP, TouchPath(540, 10, 540, 2390)))
        assertNull(placement.edgeFor(PillEdge.TOP, TouchPath(300, 10, 800, 2390)))
    }

    @Test
    fun aPassThatIsOutOfTimeThrowsInsteadOfReturningAPart() {
        var now = 0L
        var asked = 0
        class Slow(val depth: Int) : UiNode by FakeNode(text = "Row $depth") {
            override fun children(deadline: PassDeadline): List<UiNode> {
                asked++
                now += 100
                return listOf(Slow(depth + 1))
            }
        }
        val read = ScreenRead(SCREEN, listOf(window("com.example.notes", Slow(0))), null)
        val error = runCatching { extractor.extract(read, PassDeadline(1_000) { now }) }.exceptionOrNull()
        assertEquals(ErrorCode.DEADLINE_EXCEEDED, (error as BridgeException).code)
        assertEquals("nothing is asked after the end", 10, asked)
    }

    @Test
    fun manyWindowsCannotOutlastThePass() {
        var now = 0L
        val slow = object : UiNode by FakeNode(text = "x") {
            override fun children(deadline: PassDeadline): List<UiNode> = emptyList<UiNode>().also { now += 400 }
        }
        val read = ScreenRead(SCREEN, (1..50).map { window("com.example.notes", slow, id = it) }, null)
        val error = runCatching { extractor.extract(read, PassDeadline(1_000) { now }) }.exceptionOrNull()
        assertEquals(ErrorCode.DEADLINE_EXCEEDED, (error as BridgeException).code)
        assertEquals(1_200, now)
    }

    @Test
    fun typedTextGoesToTheCursor() {
        assertEquals("abXcd", TextInsertion.insert("abcd", 2, 2, "X"))
        assertEquals("aXd", TextInsertion.insert("abcd", 3, 1, "X"))
        assertEquals("abcdX", TextInsertion.insert("abcd", -1, -1, "X"))
    }
}

