package com.rustdive.app

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.concurrent.atomic.AtomicLong

enum class ChatRole {
    USER,
    ASSISTANT
}

data class ChatMessage(
    val id: Long,
    val role: ChatRole,
    val text: String,
    val isError: Boolean = false,
    val usageBadge: String = "",
    val handledLocally: Boolean = false,
    val source: String = "app",
    val timestampMs: Long = System.currentTimeMillis()
)

data class ActiveRunState(
    val isRunning: Boolean = false,
    val step: Int = 0,
    val statusText: String = "",
    val usageBadge: String = "",
    val handledLocally: Boolean = false,
    val source: String = ""
)

object ConversationStore {
    const val MAX_MESSAGES = 100

    private val idCounter = AtomicLong(1L)
    private val _messages = MutableStateFlow<List<ChatMessage>>(emptyList())
    val messages: StateFlow<List<ChatMessage>> = _messages.asStateFlow()

    private val _activeRunState = MutableStateFlow(ActiveRunState())
    val activeRunState: StateFlow<ActiveRunState> = _activeRunState.asStateFlow()

    fun appendUser(text: String, source: String = "app"): ChatMessage {
        val msg = ChatMessage(
            id = idCounter.getAndIncrement(),
            role = ChatRole.USER,
            text = text.trim(),
            source = source
        )
        appendBounded(msg)
        return msg
    }

    fun appendAssistant(
        text: String,
        isError: Boolean = false,
        usageBadge: String = "",
        handledLocally: Boolean = false,
        source: String = "app"
    ): ChatMessage {
        val msg = ChatMessage(
            id = idCounter.getAndIncrement(),
            role = ChatRole.ASSISTANT,
            text = text,
            isError = isError,
            usageBadge = usageBadge,
            handledLocally = handledLocally,
            source = source
        )
        appendBounded(msg)
        return msg
    }

    private fun appendBounded(msg: ChatMessage) {
        _messages.update { current ->
            val combined = current + msg
            if (combined.size > MAX_MESSAGES) {
                combined.takeLast(MAX_MESSAGES)
            } else {
                combined
            }
        }
    }

    fun updateActiveRun(state: ActiveRunState) {
        _activeRunState.value = state
    }

    fun clear() {
        _messages.value = emptyList()
    }
}
