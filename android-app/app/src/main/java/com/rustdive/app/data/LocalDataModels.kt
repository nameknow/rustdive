package com.rustdive.app.data

data class UserRoutine(
    val id: String,
    val label: String,
    val command: String,
    val enabled: Boolean = true,
    val hitCount: Int = 0
)

data class LearnedWorkflow(
    val key: String,
    val label: String,
    val command: String,
    val hitCount: Int = 0,
    val lastUsedEpochMs: Long = 0L
)

data class QuickChipItem(
    val id: String,
    val label: String,
    val command: String,
    val kind: Kind
) {
    enum class Kind { BUILT_IN, LAST_COMMAND, USER_ROUTINE, LEARNED_WORKFLOW }
}

data class SavingsSnapshot(
    val sessionLocalCount: Int,
    val sessionSavedCalls: Int,
    val totalLocalCount: Int,
    val totalSavedCalls: Int
)
