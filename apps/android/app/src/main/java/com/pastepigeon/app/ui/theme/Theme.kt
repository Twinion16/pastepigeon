package com.pastepigeon.app.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val LightColors = lightColorScheme(
    primary = Color(0xFF4F46E5),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFE0E7FF),
    onPrimaryContainer = Color(0xFF1E1B4B),
    secondary = Color(0xFF0E7490),
    onSecondary = Color.White,
    background = Color(0xFFF4F5FB),
    onBackground = Color(0xFF131829),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF131829),
    surfaceVariant = Color(0xFFECEEF7),
    onSurfaceVariant = Color(0xFF4B5468),
    outline = Color(0xFFCBD2E2),
    error = Color(0xFFDC2626),
)

private val DarkColors = darkColorScheme(
    primary = Color(0xFF818CF8),
    onPrimary = Color(0xFF14123A),
    primaryContainer = Color(0xFF2D2A6E),
    onPrimaryContainer = Color(0xFFE0E7FF),
    secondary = Color(0xFF67E8F9),
    onSecondary = Color(0xFF083344),
    background = Color(0xFF0B0F1C),
    onBackground = Color(0xFFEEF1FB),
    surface = Color(0xFF121829),
    onSurface = Color(0xFFEEF1FB),
    surfaceVariant = Color(0xFF1E2742),
    onSurfaceVariant = Color(0xFFB1BAD4),
    outline = Color(0xFF354168),
    error = Color(0xFFF87171),
)

@Composable
fun PastePigeonTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = if (isSystemInDarkTheme()) DarkColors else LightColors,
        content = content,
    )
}
