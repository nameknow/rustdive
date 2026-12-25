package com.rustdive.app.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.rustdive.app.data.LearnedWorkflow
import com.rustdive.app.data.QuickChipItem
import com.rustdive.app.data.UserRoutine

fun buildQuickChips(
    lastCommand: String?,
    routines: List<UserRoutine>,
    workflows: List<LearnedWorkflow>,
    maxDynamic: Int = 5
): List<QuickChipItem> {
    val chips = mutableListOf(
        QuickChipItem("builtin_chess", "Satranç Oyna", "Satranç oyna", QuickChipItem.Kind.BUILT_IN),
        QuickChipItem("builtin_summary", "Ekranı Özetle", "Ekranda ne var özetle", QuickChipItem.Kind.BUILT_IN)
    )
    if (!lastCommand.isNullOrBlank()) {
        chips += QuickChipItem("last_cmd", "Son Komut", lastCommand, QuickChipItem.Kind.LAST_COMMAND)
    }
    val seen = chips.map { it.command.lowercase() }.toMutableSet()
    val dynamic = buildList {
        routines.filter { it.enabled }.forEach { r ->
            if (seen.add(r.command.lowercase())) {
                add(QuickChipItem("r_${r.id}", r.label, r.command, QuickChipItem.Kind.USER_ROUTINE))
            }
        }
        workflows.forEach { w ->
            if (seen.add(w.command.lowercase())) {
                add(QuickChipItem("w_${w.key}", w.label, w.command, QuickChipItem.Kind.LEARNED_WORKFLOW))
            }
        }
    }.take(maxDynamic)
    return chips + dynamic
}

@Composable
fun QuickChipsRow(
    chips: List<QuickChipItem>,
    visible: Boolean,
    onChipClick: (QuickChipItem) -> Unit,
    modifier: Modifier = Modifier
) {
    AnimatedVisibility(
        visible = visible && chips.isNotEmpty(),
        enter = fadeIn(tween(140)) + expandVertically(tween(160)),
        exit = fadeOut(tween(100)) + shrinkVertically(tween(120))
    ) {
        LazyRow(
            modifier = modifier
                .fillMaxWidth()
                .padding(bottom = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            contentPadding = PaddingValues(horizontal = 2.dp)
        ) {
            items(chips, key = { it.id }) { chip ->
                val isBuiltIn = chip.kind == QuickChipItem.Kind.BUILT_IN
                Surface(
                    shape = RoundedCornerShape(16.dp),
                    color = if (isBuiltIn) {
                        MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.92f)
                    } else {
                        MaterialTheme.colorScheme.surfaceContainerHigh.copy(alpha = 0.90f)
                    },
                    border = BorderStroke(0.75.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.65f)),
                    tonalElevation = 1.dp,
                    modifier = Modifier
                        .height(30.dp)
                        .clickable { onChipClick(chip) }
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        when (chip.kind) {
                            QuickChipItem.Kind.LAST_COMMAND -> Text("↺", style = MaterialTheme.typography.labelSmall)
                            QuickChipItem.Kind.USER_ROUTINE -> Text("★", style = MaterialTheme.typography.labelSmall)
                            else -> Unit
                        }
                        Text(
                            text = chip.label,
                            style = MaterialTheme.typography.labelSmall,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            color = MaterialTheme.colorScheme.onSurface
                        )
                    }
                }
            }
        }
    }
}

@Composable
fun SavingsBadge(totalLocalCount: Int, modifier: Modifier = Modifier) {
    if (totalLocalCount <= 0) return
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.85f)
    ) {
        Text(
            text = "⚡ $totalLocalCount yerel · 0 token",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onTertiaryContainer,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp)
        )
    }
}
