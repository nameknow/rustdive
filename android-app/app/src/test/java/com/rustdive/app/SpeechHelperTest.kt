package com.rustdive.app

import android.speech.SpeechRecognizer
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SpeechHelperTest {

    @Test
    fun suppressesPhantomClientAndNoMatchErrorsWhenNotListening() {
        assertTrue(SpeechHelper.shouldSuppressError(wasListening = false, SpeechRecognizer.ERROR_CLIENT))
        assertTrue(SpeechHelper.shouldSuppressError(wasListening = false, SpeechRecognizer.ERROR_NO_MATCH))
    }

    @Test
    fun keepsRealErrorsWhenListeningOrPermissionDenied() {
        assertFalse(SpeechHelper.shouldSuppressError(wasListening = true, SpeechRecognizer.ERROR_CLIENT))
        assertFalse(SpeechHelper.shouldSuppressError(wasListening = true, SpeechRecognizer.ERROR_NO_MATCH))
        assertFalse(SpeechHelper.shouldSuppressError(wasListening = false, SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS))
        assertFalse(SpeechHelper.shouldSuppressError(wasListening = false, SpeechRecognizer.ERROR_NETWORK))
    }
}
