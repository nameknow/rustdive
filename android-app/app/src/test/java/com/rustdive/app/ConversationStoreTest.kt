package com.rustdive.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class ConversationStoreTest {

    @Before
    fun setUp() {
        ConversationStore.clear()
        ConversationStore.updateActiveRun(ActiveRunState())
    }

    @Test
    fun appendsUserAndAssistantMessagesWithMetadata() {
        val user = ConversationStore.appendUser("  Wi-Fi kapat  ", source = "overlay")
        assertEquals(ChatRole.USER, user.role)
        assertEquals("Wi-Fi kapat", user.text)
        assertEquals("overlay", user.source)

        val assistant = ConversationStore.appendAssistant(
            text = "Wi-Fi kapatıldı.",
            isError = false,
            usageBadge = "0 token · Yerel",
            handledLocally = true,
            source = "overlay"
        )
        assertEquals(ChatRole.ASSISTANT, assistant.role)
        assertEquals("0 token · Yerel", assistant.usageBadge)
        assertTrue(assistant.handledLocally)
        assertFalse(assistant.isError)

        val err = ConversationStore.appendAssistant(
            text = "Bağlantı hatası",
            isError = true,
            usageBadge = "1 istek · 400 in / 10 out",
            handledLocally = false,
            source = "app"
        )
        assertTrue(err.isError)
        assertEquals("app", err.source)

        assertEquals(3, ConversationStore.messages.value.size)

        ConversationStore.clear()
        assertTrue(ConversationStore.messages.value.isEmpty())
    }

    @Test
    fun enforcesMax100MessagesCapAndTracksActiveRunState() {
        for (i in 1..120) {
            ConversationStore.appendUser("msg-$i", source = "app")
        }
        val list = ConversationStore.messages.value
        assertEquals(ConversationStore.MAX_MESSAGES, list.size)
        assertEquals("msg-21", list.first().text)
        assertEquals("msg-120", list.last().text)

        val running = ActiveRunState(
            isRunning = true,
            step = 2,
            statusText = "Ekran okunuyor...",
            usageBadge = "1 istek · 500 in / 40 out",
            handledLocally = false,
            source = "overlay"
        )
        ConversationStore.updateActiveRun(running)
        assertEquals(running, ConversationStore.activeRunState.value)

        ConversationStore.updateActiveRun(ActiveRunState())
        assertFalse(ConversationStore.activeRunState.value.isRunning)
    }
}
