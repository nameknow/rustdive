package com.rustdive.app

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class ConfigJsonTest {

    @Test
    fun buildsGeminiAndDeepSeekConfigsIndependently() {
        val geminiJson = AppConfig.buildRustConfigJson(
            provider = "gemini",
            apiKey = "AIza-gem",
            modelId = "gemini-3.5-flash-lite",
            maxSteps = 25
        )
        val gem = JSONObject(geminiJson)
        assertEquals("gemini", gem.getString("provider"))
        assertEquals("AIza-gem", gem.getString("api_key"))
        assertEquals("gemini-3.5-flash-lite", gem.getString("model_id"))
        assertEquals(25, gem.getInt("max_steps"))

        val dsJson = AppConfig.buildRustConfigJson(
            provider = "DEEPSEEK",
            apiKey = "sk-ds",
            modelId = "deepseek-reasoner",
            maxSteps = 999
        )
        val ds = JSONObject(dsJson)
        assertEquals("deepseek", ds.getString("provider"))
        assertEquals("sk-ds", ds.getString("api_key"))
        assertEquals("deepseek-reasoner", ds.getString("model_id"))
        assertEquals(30, ds.getInt("max_steps"))
        assertEquals(12, AppConfig().maxSteps)
    }

    @Test
    fun clampsLowMaxStepsAndSelectsActiveProvider() {
        val cfg = AppConfig(
            activeProvider = AppConfig.PROVIDER_DEEPSEEK,
            geminiApiKey = "gem-key",
            geminiModelId = "gemini-2.5-flash-lite",
            deepseekApiKey = "ds-key",
            deepseekModelId = "deepseek-chat",
            maxSteps = 0
        )
        val parsed = JSONObject(cfg.toRustConfigJson())
        assertEquals("deepseek", parsed.getString("provider"))
        assertEquals("ds-key", parsed.getString("api_key"))
        assertEquals("deepseek-chat", parsed.getString("model_id"))
        assertEquals(1, parsed.getInt("max_steps"))
        assertEquals(false, parsed.has("installed_apps"))
    }

    @Test
    fun serializesInstalledAppsAndOmitsWhenEmpty() {
        val apps = listOf(
            "Garanti BBVA" to "com.garanti.cepsubes",
            "e-Devlet" to "tr.gov.turkiye.edevlet.kapisi"
        )
        val json = JSONObject(
            AppConfig.buildRustConfigJson(
                provider = "gemini",
                apiKey = "AIza-key",
                modelId = "gemini-2.5-flash-lite",
                maxSteps = 15,
                installedApps = apps
            )
        )
        val arr = json.getJSONArray("installed_apps")
        assertEquals(2, arr.length())
        assertEquals("Garanti BBVA", arr.getJSONArray(0).getString(0))
        assertEquals("com.garanti.cepsubes", arr.getJSONArray(0).getString(1))
        assertEquals("e-Devlet", arr.getJSONArray(1).getString(0))
        assertEquals("tr.gov.turkiye.edevlet.kapisi", arr.getJSONArray(1).getString(1))
    }
}
