package com.digitalku.focusflow.ui

import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.LocalActivity
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.core.graphics.drawable.toDrawable
import com.digitalku.focusflow.Look

private val Light = lightColorScheme(
    primary = Color(0xFF1D4ED8),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFDBE6FF),
    onPrimaryContainer = Color(0xFF12307F),
    secondary = Color(0xFF475A7A),
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFDFE8F8),
    onSecondaryContainer = Color(0xFF1E2F4D),
    background = Color(0xFFF8FAFC),
    onBackground = Color(0xFF111827),
    surface = Color(0xFFF8FAFC),
    onSurface = Color(0xFF111827),
    surfaceVariant = Color(0xFFE6EBF3),
    onSurfaceVariant = Color(0xFF566173),
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = Color(0xFFF1F5FA),
    surfaceContainer = Color(0xFFECF1F8),
    surfaceContainerHigh = Color(0xFFE6ECF5),
    surfaceContainerHighest = Color(0xFFDFE6F1),
    outline = Color(0xFF7B8799),
    outlineVariant = Color(0xFFD5DCE7),
    error = Color(0xFFC62828),
    inverseSurface = Color(0xFF263042),
    inverseOnSurface = Color(0xFFEFF3FA),
    inversePrimary = Color(0xFF9DBDFF),
)

private val Dark = darkColorScheme(
    primary = Color(0xFF9DBDFF),
    onPrimary = Color(0xFF0B2463),
    primaryContainer = Color(0xFF244389),
    onPrimaryContainer = Color(0xFFDBE6FF),
    secondary = Color(0xFFB4C5E4),
    onSecondary = Color(0xFF1E2F4D),
    secondaryContainer = Color(0xFF2C3B55),
    onSecondaryContainer = Color(0xFFDFE8F8),
    background = Color(0xFF0F141C),
    onBackground = Color(0xFFE5EAF2),
    surface = Color(0xFF0F141C),
    onSurface = Color(0xFFE5EAF2),
    surfaceVariant = Color(0xFF2A3341),
    onSurfaceVariant = Color(0xFFA5B0C1),
    surfaceContainerLowest = Color(0xFF0A0E14),
    surfaceContainerLow = Color(0xFF151B25),
    surfaceContainer = Color(0xFF19202B),
    surfaceContainerHigh = Color(0xFF222A37),
    surfaceContainerHighest = Color(0xFF2B3443),
    outline = Color(0xFF7F8B9E),
    outlineVariant = Color(0xFF2D3645),
    error = Color(0xFFFF9A92),
    inverseSurface = Color(0xFFDFE6F1),
    inverseOnSurface = Color(0xFF1B2331),
    inversePrimary = Color(0xFF1D4ED8),
)

/** Colors with one meaning everywhere, as in the Linux app. */
@Immutable
data class Signals(val overdue: Color, val soon: Color, val waiting: Color, val flag: Color)

private val LightSignals =
    Signals(Color(0xFFC62828), Color(0xFF9A5B00), Color(0xFF0369A1), Color(0xFFE66100))
private val DarkSignals =
    Signals(Color(0xFFFF9A92), Color(0xFFF5C26B), Color(0xFF7CCBF5), Color(0xFFFFA348))

val LocalSignals = staticCompositionLocalOf { LightSignals }

@Composable
fun FocusFlowTheme(look: Look, content: @Composable () -> Unit) {
    val dark = when (look) {
        Look.System -> isSystemInDarkTheme()
        Look.Light -> false
        Look.Dark -> true
    }
    val activity = LocalActivity.current as? ComponentActivity
    // The clock and the navigation buttons have to stand out against the app's own colours.
    LaunchedEffect(activity, dark) {
        val bars = SystemBarStyle.auto(android.graphics.Color.TRANSPARENT, android.graphics.Color.TRANSPARENT) { dark }
        activity?.enableEdgeToEdge(bars, bars)
        activity?.window?.setBackgroundDrawable((if (dark) Dark else Light).background.toArgb().toDrawable())
    }
    CompositionLocalProvider(LocalSignals provides if (dark) DarkSignals else LightSignals) {
        MaterialTheme(colorScheme = if (dark) Dark else Light, content = content)
    }
}
