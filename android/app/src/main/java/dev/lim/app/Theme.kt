package dev.lim.app

// Colours from the design, the same as lim-desktop's. Amber means you are
// needed, blue means you are here.

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

class Palette(val dark: Boolean) {
    private val pick = { light: Long, dk: Long -> Color(0xff000000 or if (dark) dk else light) }
    val chrome = pick(0xf3f4f5, 0x141415)
    val surface = pick(0xffffff, 0x1b1c1e)
    val raised = pick(0xf7f8f9, 0x222326)
    val ink = pick(0x1c1d1f, 0xececee)
    val ink2 = pick(0x5b6068, 0xa9adb4)
    val ink3 = pick(0x666b72, 0x8d929a)
    val edge = pick(0xdadce0, 0x34363a)
    val line = pick(0xe8e9eb, 0x2a2c2f)
    val sel = pick(0xe4e6e9, 0x2e3034)
    val here = pick(0x2f5fd0, 0x86a8ff)
    val need = pick(0xa44e00, 0xf0932f)
    val needBg = pick(0xfff5e9, 0x2d2318)
    val bad = pick(0xb42318, 0xff8a80)
    private val marks = mapOf(
        "red" to pick(0xc4332b, 0xff8a80),
        "green" to pick(0x1f8a4c, 0x6fd39a),
        "purple" to pick(0x7c4dcc, 0xb99aff),
        "teal" to pick(0x0e7f8c, 0x5fd0dc),
        "pink" to pick(0xc0367c, 0xf58cc0),
    )
    fun mark(name: String?): Color? = marks[name]
    val del = pick(0xfbe3e1, 0x47211f)
    val add = pick(0xddf1e1, 0x1c3a26)
}

val LocalPalette = staticCompositionLocalOf { Palette(false) }

@Composable
fun LimTheme(dark: Boolean, content: @Composable () -> Unit) {
    val p = Palette(dark)
    val scheme = (if (dark) darkColorScheme() else lightColorScheme()).copy(
        primary = p.here, onPrimary = p.surface, background = p.surface, onBackground = p.ink,
        surface = p.surface, onSurface = p.ink, onSurfaceVariant = p.ink2, outline = p.edge,
        outlineVariant = p.line, error = p.bad, surfaceContainer = p.raised,
        surfaceContainerHigh = p.raised, surfaceContainerHighest = p.raised,
        secondaryContainer = p.sel, onSecondaryContainer = p.ink,
    )
    val type = Typography(
        bodyLarge = TextStyle(fontSize = 14.sp, lineHeight = 22.sp),
        bodyMedium = TextStyle(fontSize = 13.sp, lineHeight = 18.sp),
        bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 16.sp),
        titleMedium = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold),
        titleLarge = TextStyle(fontSize = 20.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold),
        labelLarge = TextStyle(fontSize = 13.sp, fontWeight = FontWeight.Medium),
    )
    CompositionLocalProvider(LocalPalette provides p) {
        MaterialTheme(colorScheme = scheme, typography = type, content = content)
    }
}
