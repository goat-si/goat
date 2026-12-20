package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.push.alertPreviewLine

class PhoneAlertSanitizerTest {
    @Test fun skipsCodeAndRemovesMarkdownLinks() {
        assertEquals("Hello world", alertPreviewLine("```\nsecret\n```\n## Hello [world](https://example.com)"))
        assertNull(alertPreviewLine("```\nsecret\n```"))
    }
    @Test fun boundsUnicodePreview() {
        assertEquals("😀".repeat(159) + "…", alertPreviewLine("😀".repeat(161)))
    }
}
