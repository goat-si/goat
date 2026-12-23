package ai.trygoat.bridge.access

import android.text.InputType
import ai.trygoat.bridge.FakeNode
import ai.trygoat.bridge.SCREEN
import ai.trygoat.bridge.notify.ProtectedTextMatcher
import ai.trygoat.bridge.window
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ScreenTreeExtractorTest {
    private val policy = ScreenPolicy(SensitivePackageGuard("ai.trygoat.bridge") { emptySet() })
    private val extractor = ScreenTreeExtractor(policy, ProtectedTextMatcher(ByteArray(32)))

    private fun extract(vararg nodes: UiNode, above: List<UiWindow> = emptyList()): ScreenTree {
        val root = FakeNode(className = "android.widget.FrameLayout", kids = nodes.toList())
        return extractor.extract(ScreenRead(SCREEN, above + window("com.example.notes", root), null))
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
        assertEquals("482 913", extract(code).elements.single().text)
    }

    @Test
    fun guardKnowsProtectedAppsWithoutCatchingOthers() {
        val guard = SensitivePackageGuard("ai.trygoat.bridge") { emptySet() }
        for (name in listOf("viva.republica.toss", "com.example.mybank", "com.foo.authenticator", "com.samsung.android.spay")) {
            assertTrue(name, guard.isBlocked(name))
        }
        for (name in listOf("com.example.player", "com.example.notes", "com.google.android.youtube", "com.example.display")) {
            assertFalse(name, guard.isBlocked(name))
        }
    }

    @Test
    fun thePillLeavesTheBandOfATouch() {
        val placement = PillPlacement(2400, 150, 150, 50)
        assertEquals(PillEdge.TOP, placement.edgeFor(PillEdge.TOP, 1200, 1200))
        assertEquals(PillEdge.BOTTOM, placement.edgeFor(PillEdge.TOP, 200, 200))
        assertEquals(PillEdge.TOP, placement.edgeFor(PillEdge.BOTTOM, 2300, 2300))
        assertNull(placement.edgeFor(PillEdge.TOP, 100, 2350))
    }

    @Test
    fun typedTextGoesToTheCursor() {
        assertEquals("abXcd", TextInsertion.insert("abcd", 2, 2, "X"))
        assertEquals("aXd", TextInsertion.insert("abcd", 3, 1, "X"))
        assertEquals("abcdX", TextInsertion.insert("abcd", -1, -1, "X"))
    }
}

