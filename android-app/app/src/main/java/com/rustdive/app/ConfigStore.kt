package com.rustdive.app

import android.content.Context
import android.content.SharedPreferences
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey
import org.json.JSONArray
import org.json.JSONObject

data class AppConfig(
    val activeProvider: String = PROVIDER_GEMINI,
    val geminiApiKey: String = "",
    val geminiModelId: String = DEFAULT_GEMINI_MODEL,
    val deepseekApiKey: String = "",
    val deepseekModelId: String = DEFAULT_DEEPSEEK_MODEL,
    val maxSteps: Int = DEFAULT_MAX_STEPS,
    val sttLocale: String = DEFAULT_STT_LOCALE
) {
    fun activeApiKey(): String =
        if (activeProvider == PROVIDER_DEEPSEEK) deepseekApiKey else geminiApiKey

    fun activeModelId(): String =
        if (activeProvider == PROVIDER_DEEPSEEK) deepseekModelId else geminiModelId

    fun toRustConfigJson(installedApps: List<Pair<String, String>> = emptyList()): String =
        buildRustConfigJson(
            provider = activeProvider,
            apiKey = activeApiKey().trim(),
            modelId = activeModelId().trim(),
            maxSteps = maxSteps,
            installedApps = installedApps
        )

    companion object {
        const val PROVIDER_GEMINI = "gemini"
        const val PROVIDER_DEEPSEEK = "deepseek"
        const val DEFAULT_GEMINI_MODEL = "gemini-2.5-flash-lite"
        const val DEFAULT_DEEPSEEK_MODEL = "deepseek-chat"
        const val DEFAULT_MAX_STEPS = 20
        const val MIN_MAX_STEPS = 1
        const val MAX_MAX_STEPS = 50
        const val DEFAULT_STT_LOCALE = "tr-TR"
        const val EN_STT_LOCALE = "en-US"

        fun buildRustConfigJson(
            provider: String,
            apiKey: String,
            modelId: String,
            maxSteps: Int,
            installedApps: List<Pair<String, String>> = emptyList()
        ): String {
            val normalizedProvider =
                if (provider.equals(PROVIDER_DEEPSEEK, ignoreCase = true)) PROVIDER_DEEPSEEK else PROVIDER_GEMINI
            val obj = JSONObject()
                .put("provider", normalizedProvider)
                .put("api_key", apiKey)
                .put("model_id", modelId)
                .put("max_steps", maxSteps.coerceIn(MIN_MAX_STEPS, MAX_MAX_STEPS))
            if (installedApps.isNotEmpty()) {
                val arr = JSONArray()
                for ((label, pkg) in installedApps) {
                    arr.put(JSONArray().put(label).put(pkg))
                }
                obj.put("installed_apps", arr)
            }
            return obj.toString()
        }
    }
}

class ConfigStore(context: Context) {
    private val prefs: SharedPreferences = createEncryptedPrefs(context.applicationContext)

    fun load(): AppConfig {
        val provider = prefs.getString(KEY_ACTIVE_PROVIDER, AppConfig.PROVIDER_GEMINI)
            ?: AppConfig.PROVIDER_GEMINI
        return AppConfig(
            activeProvider = if (provider == AppConfig.PROVIDER_DEEPSEEK) AppConfig.PROVIDER_DEEPSEEK else AppConfig.PROVIDER_GEMINI,
            geminiApiKey = prefs.getString(KEY_GEMINI_API_KEY, "") ?: "",
            geminiModelId = prefs.getString(KEY_GEMINI_MODEL_ID, AppConfig.DEFAULT_GEMINI_MODEL)
                ?.ifBlank { AppConfig.DEFAULT_GEMINI_MODEL } ?: AppConfig.DEFAULT_GEMINI_MODEL,
            deepseekApiKey = prefs.getString(KEY_DEEPSEEK_API_KEY, "") ?: "",
            deepseekModelId = prefs.getString(KEY_DEEPSEEK_MODEL_ID, AppConfig.DEFAULT_DEEPSEEK_MODEL)
                ?.ifBlank { AppConfig.DEFAULT_DEEPSEEK_MODEL } ?: AppConfig.DEFAULT_DEEPSEEK_MODEL,
            maxSteps = prefs.getInt(KEY_MAX_STEPS, AppConfig.DEFAULT_MAX_STEPS)
                .coerceIn(AppConfig.MIN_MAX_STEPS, AppConfig.MAX_MAX_STEPS),
            sttLocale = prefs.getString(KEY_STT_LOCALE, AppConfig.DEFAULT_STT_LOCALE)
                ?: AppConfig.DEFAULT_STT_LOCALE
        )
    }

    fun save(config: AppConfig) {
        prefs.edit()
            .putString(KEY_ACTIVE_PROVIDER, config.activeProvider)
            .putString(KEY_GEMINI_API_KEY, config.geminiApiKey.trim())
            .putString(KEY_GEMINI_MODEL_ID, config.geminiModelId.trim())
            .putString(KEY_DEEPSEEK_API_KEY, config.deepseekApiKey.trim())
            .putString(KEY_DEEPSEEK_MODEL_ID, config.deepseekModelId.trim())
            .putInt(KEY_MAX_STEPS, config.maxSteps.coerceIn(AppConfig.MIN_MAX_STEPS, AppConfig.MAX_MAX_STEPS))
            .putString(KEY_STT_LOCALE, config.sttLocale)
            .apply()
    }

    private fun createEncryptedPrefs(context: Context): SharedPreferences {
        val masterKey = MasterKey.Builder(context)
            .setKeyScheme(MasterKey.KeyScheme.AES256_GCM)
            .build()
        return EncryptedSharedPreferences.create(
            context,
            PREFS_NAME,
            masterKey,
            EncryptedSharedPreferences.PrefKeyEncryptionScheme.AES256_SIV,
            EncryptedSharedPreferences.PrefValueEncryptionScheme.AES256_GCM
        )
    }

    companion object {
        private const val PREFS_NAME = "rustdive_secure_config"
        private const val KEY_ACTIVE_PROVIDER = "active_provider"
        private const val KEY_GEMINI_API_KEY = "gemini_api_key"
        private const val KEY_GEMINI_MODEL_ID = "gemini_model_id"
        private const val KEY_DEEPSEEK_API_KEY = "deepseek_api_key"
        private const val KEY_DEEPSEEK_MODEL_ID = "deepseek_model_id"
        private const val KEY_MAX_STEPS = "max_steps"
        private const val KEY_STT_LOCALE = "stt_locale"
    }
}
