package com.rustdive.app

object TextInputHelper {
    private val SAFE_ASCII_REGEX = Regex("^[A-Za-z0-9._:@/+-]+$")

    /**
     * Android `input text` corrupts Turkish characters (ç, ğ, ı, İ, ö, ş, ü, Ç, Ğ, Ö, Ş, Ü),
     * spaces, newlines, emojis, and shell metacharacters. Only plain single-token safe ASCII
     * strings go through `input text`; everything else uses clipboard + KEYCODE_PASTE (279).
     */
    fun requiresClipboardPaste(text: String): Boolean {
        if (text.isEmpty()) return true
        return !SAFE_ASCII_REGEX.matches(text)
    }

    fun shellEscapeSingleQuoted(value: String): String {
        return "'" + value.replace("'", "'\"'\"'") + "'"
    }
}
