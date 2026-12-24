package com.rustdive.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TextInputHelperTest {

    @Test
    fun turkishAndSpecialStringsRequireClipboardPaste() {
        assertTrue(TextInputHelper.requiresClipboardPaste("İstanbul'da güneşli hava: çğıİöşüÇĞÖŞÜ"))
        assertTrue(TextInputHelper.requiresClipboardPaste("ç"))
        assertTrue(TextInputHelper.requiresClipboardPaste("ğ"))
        assertTrue(TextInputHelper.requiresClipboardPaste("ı"))
        assertTrue(TextInputHelper.requiresClipboardPaste("İ"))
        assertTrue(TextInputHelper.requiresClipboardPaste("ö"))
        assertTrue(TextInputHelper.requiresClipboardPaste("ş"))
        assertTrue(TextInputHelper.requiresClipboardPaste("ü"))
        assertTrue(TextInputHelper.requiresClipboardPaste("hello world"))
        assertTrue(TextInputHelper.requiresClipboardPaste("a;rm -rf /"))
        assertTrue(TextInputHelper.requiresClipboardPaste("line1\nline2"))
        assertTrue(TextInputHelper.requiresClipboardPaste("🚀"))
        assertTrue(TextInputHelper.requiresClipboardPaste(""))
    }

    @Test
    fun simpleAsciiTokensUseDirectInputText() {
        assertFalse(TextInputHelper.requiresClipboardPaste("wifi123"))
        assertFalse(TextInputHelper.requiresClipboardPaste("user@host.com"))
        assertFalse(TextInputHelper.requiresClipboardPaste("com.android.settings"))
        assertFalse(TextInputHelper.requiresClipboardPaste("a-b_c:1/2+3"))
    }

    @Test
    fun shellEscapeSingleQuotedHandlesQuotes() {
        assertEquals("'simple'", TextInputHelper.shellEscapeSingleQuoted("simple"))
        assertEquals("'don'\"'\"'t'", TextInputHelper.shellEscapeSingleQuoted("don't"))
    }
}
