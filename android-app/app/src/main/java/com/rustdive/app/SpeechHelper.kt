package com.rustdive.app

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer

class SpeechHelper(
    private val context: Context,
    private val onListeningChanged: (Boolean) -> Unit,
    private val onPartialResult: (String) -> Unit,
    private val onFinalResult: (String) -> Unit,
    private val onError: (String) -> Unit
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private var recognizer: SpeechRecognizer? = null
    private var listening = false

    fun toggle(localeTag: String) {
        mainHandler.post {
            if (listening) {
                stopInternal()
            } else {
                startInternal(localeTag)
            }
        }
    }

    fun stop() {
        mainHandler.post { stopInternal() }
    }

    fun destroy() {
        mainHandler.post {
            val wasListening = listening
            listening = false
            try {
                if (wasListening) {
                    recognizer?.cancel()
                }
                recognizer?.destroy()
            } catch (_: Exception) {
            }
            recognizer = null
            onListeningChanged(false)
        }
    }

    private fun startInternal(localeTag: String) {
        if (!SpeechRecognizer.isRecognitionAvailable(context)) {
            onError("Bu cihazda ücretsiz ses tanıma servisi bulunamadı.")
            return
        }

        if (recognizer == null) {
            recognizer = SpeechRecognizer.createSpeechRecognizer(context.applicationContext).also { sr ->
                sr.setRecognitionListener(listener)
            }
        }

        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            putExtra(RecognizerIntent.EXTRA_LANGUAGE, localeTag)
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_PREFERENCE, localeTag)
            putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
        }

        try {
            listening = true
            onListeningChanged(true)
            recognizer?.startListening(intent)
        } catch (e: Exception) {
            listening = false
            onListeningChanged(false)
            onError(e.message ?: "Ses tanıma başlatılamadı.")
        }
    }

    private fun stopInternal() {
        if (!listening) return
        listening = false
        try {
            recognizer?.stopListening()
        } catch (_: Exception) {
        }
        onListeningChanged(false)
    }

    private val listener = object : RecognitionListener {
        override fun onReadyForSpeech(params: Bundle?) {
            listening = true
            onListeningChanged(true)
        }

        override fun onBeginningOfSpeech() {}
        override fun onRmsChanged(rmsdB: Float) {}
        override fun onBufferReceived(buffer: ByteArray?) {}

        override fun onEndOfSpeech() {
            listening = false
            onListeningChanged(false)
        }

        override fun onError(error: Int) {
            val wasListening = listening
            listening = false
            onListeningChanged(false)
            if (shouldSuppressError(wasListening, error)) {
                return
            }
            val msg = when (error) {
                SpeechRecognizer.ERROR_AUDIO -> "Ses kaydı hatası."
                SpeechRecognizer.ERROR_CLIENT -> "Ses istemcisi hatası."
                SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> "Mikrofon izni verilmedi."
                SpeechRecognizer.ERROR_NETWORK -> "Ses tanıma için ağ hatası."
                SpeechRecognizer.ERROR_NETWORK_TIMEOUT -> "Ses tanıma ağı zaman aşımına uğradı."
                SpeechRecognizer.ERROR_NO_MATCH -> "Konuşma anlaşılamadı."
                SpeechRecognizer.ERROR_RECOGNIZER_BUSY -> "Ses tanıma meşgul, tekrar deneyin."
                SpeechRecognizer.ERROR_SERVER -> "Ses tanıma sunucusu hatası."
                SpeechRecognizer.ERROR_SPEECH_TIMEOUT -> "Ses algılanmadı."
                else -> "Ses tanıma hatası ($error)."
            }
            onError(msg)
        }

        override fun onResults(results: Bundle?) {
            listening = false
            onListeningChanged(false)
            val text = results
                ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                ?.firstOrNull()
                ?.trim()
                .orEmpty()
            if (text.isNotEmpty()) {
                onFinalResult(text)
            } else {
                onError("Konuşma anlaşılamadı.")
            }
        }

        override fun onPartialResults(partialResults: Bundle?) {
            val text = partialResults
                ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                ?.firstOrNull()
                ?.trim()
                .orEmpty()
            if (text.isNotEmpty()) {
                onPartialResult(text)
            }
        }

        override fun onEvent(eventType: Int, params: Bundle?) {}
    }

    companion object {
        /**
         * Suppresses phantom ERROR_CLIENT / ERROR_NO_MATCH callbacks delivered while
         * recognition is already inactive (`wasListening == false`).
         */
        fun shouldSuppressError(wasListening: Boolean, errorCode: Int): Boolean {
            if (!wasListening) {
                return errorCode == SpeechRecognizer.ERROR_CLIENT ||
                    errorCode == SpeechRecognizer.ERROR_NO_MATCH
            }
            return false
        }
    }
}
