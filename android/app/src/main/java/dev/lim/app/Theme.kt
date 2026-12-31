package dev.lim.app

// Colours from the design, the same as lim-desktop's. Amber means you are
// needed, blue means you are here, and a project's own colour follows its work
// around.

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.lim_ffi.CodeClass

/** [tint] is the project at hand: a mark colour, or slate. */
class Palette(val dark: Boolean, tint: String = "slate") {
    private val pick = { light: Long, dk: Long -> Color(0xff000000 or if (dark) dk else light) }
    val chrome = pick(0xffffff, 0x17181b)
    val surface = pick(0xffffff, 0x17181b)
    val raised = pick(0xf3f4f6, 0x222428)
    val ink = pick(0x17191c, 0xeff0f2)
    val ink2 = pick(0x4c525b, 0xb3b8c0)
    val ink3 = pick(0x5f6670, 0x949aa4)
    val edge = pick(0xd5d8dc, 0x34373d)
    val line = pick(0xe7e9ec, 0x2a2d32)
    val sel = pick(0xe4e6e9, 0x2e3034)
    val here = pick(0x2f5fd0, 0x86a8ff)
    val needDot = pick(0xe07a10, 0xf0932f)
    val needBg = pick(0xfff5e9, 0x2d2318)
    /** Text that says you are needed. */
    val need = pick(0xa44e00, 0xf2b066)
    val bad = pick(0xb42318, 0xff8a80)
    /** Lines added, as a number. */
    val plus = pick(0x1a7f37, 0x6fd39a)
    val del = pick(0xfbe3e1, 0x47211f)
    val add = pick(0xddf1e1, 0x1c3a26)
    /** The words that changed, inside a [del] or [add] line. */
    val delWord = pick(0xf3b9b3, 0x7a3531)
    val addWord = pick(0xa9dcb5, 0x2e6b41)
    /** Text on [accent]. */
    val on = pick(0xffffff, 0x111315)

    private val marks = mapOf(
        "red" to pick(0xc4332b, 0xff8a80),
        "green" to pick(0x1f8a4c, 0x6fd39a),
        "purple" to pick(0x7c4dcc, 0xb99aff),
        "teal" to pick(0x0e7f8c, 0x5fd0dc),
        "pink" to pick(0xc0367c, 0xf58cc0),
    )
    fun mark(name: String?): Color? = marks[name]

    /** Code, as the desktop's theme colours it. */
    val syntax = mapOf(
        CodeClass.COMMENT to pick(0x007fff, 0x9d9d9d),
        CodeClass.KEYWORD to pick(0x0433ff, 0x87b1f6),
        CodeClass.TEXT to pick(0x036a07, 0xa3e09f),
        CodeClass.NUMBER to pick(0x0433ff, 0xcc9e00),
        CodeClass.FUNCTION to pick(0x0000a2, 0xb3c5f3),
        CodeClass.TYPE to pick(0x6f42c1, 0xcba6f7),
    )

    /** The mark colours, dark enough to write on, and slate. */
    private val projects = mapOf(
        "red" to pick(0xb03a30, 0xff8a80),
        "green" to pick(0x17734a, 0x6fd39a),
        "purple" to pick(0x6b46b3, 0xb99aff),
        "teal" to pick(0x0f7180, 0x5fd0dc),
        "pink" to pick(0xad2f6d, 0xf58cc0),
        "slate" to pick(0x56606e, 0xa5adb8),
    )
    /** The colour of the project at hand, for what is filled with it. */
    val accent = projects[tint] ?: projects.getValue("slate")

    /** [part] of the project's colour over the surface. */
    fun wash(part: Float) = accent.copy(alpha = part).compositeOver(surface)
}

val LocalPalette = staticCompositionLocalOf { Palette(false) }

/** Buttons, chips and fields. */
val Flat = RoundedCornerShape(6.dp)

@Composable
fun LimTheme(dark: Boolean, tint: String = "slate", content: @Composable () -> Unit) {
    val p = Palette(dark, tint)
    // Every one is set, or Material's purple shows through somewhere.
    val scheme = (if (dark) darkColorScheme() else lightColorScheme()).copy(
        primary = p.accent, onPrimary = p.on, primaryContainer = p.wash(0.15f), onPrimaryContainer = p.ink,
        inversePrimary = p.here, secondary = p.accent, onSecondary = p.on,
        secondaryContainer = p.wash(0.15f), onSecondaryContainer = p.ink, tertiary = p.here,
        onTertiary = p.on, tertiaryContainer = p.sel, onTertiaryContainer = p.ink,
        background = p.surface, onBackground = p.ink, surface = p.surface, onSurface = p.ink,
        surfaceVariant = p.raised, onSurfaceVariant = p.ink2, surfaceTint = p.surface,
        inverseSurface = p.ink, inverseOnSurface = p.surface, error = p.bad, onError = p.surface,
        errorContainer = p.del, onErrorContainer = p.ink, outline = p.edge, outlineVariant = p.line,
        scrim = Color.Black, surfaceBright = p.surface, surfaceDim = p.raised,
        surfaceContainer = p.surface, surfaceContainerHigh = p.surface,
        surfaceContainerHighest = p.raised, surfaceContainerLow = p.surface,
        surfaceContainerLowest = p.surface,
    )
    fun text(size: Int, line: Int, weight: FontWeight = FontWeight.Normal) =
        TextStyle(fontSize = size.sp, lineHeight = line.sp, fontWeight = weight)
    val type = Typography(
        bodyLarge = text(14, 22),
        bodyMedium = text(13, 18),
        bodySmall = text(12, 16),
        // A note's three headings, the last also the title of a bar.
        titleLarge = text(20, 28, FontWeight.SemiBold),
        titleMedium = text(16, 24, FontWeight.SemiBold),
        titleSmall = text(14, 22, FontWeight.SemiBold),
        labelLarge = text(13, 18, FontWeight.Medium),
        labelMedium = text(12, 16, FontWeight.Medium),
    )
    val shapes = Shapes(
        extraSmall = Flat, small = Flat, medium = Flat,
        large = RoundedCornerShape(8.dp), extraLarge = RoundedCornerShape(10.dp),
    )
    CompositionLocalProvider(
        LocalPalette provides p,
        LocalTextSelectionColors provides TextSelectionColors(p.here, p.here.copy(alpha = 0.25f)),
    ) {
        MaterialTheme(colorScheme = scheme, typography = type, shapes = shapes, content = content)
    }
}

/** What is inside belongs to the project coloured [tint]. */
@Composable
fun Tinted(tint: String, content: @Composable () -> Unit) = LimTheme(LocalPalette.current.dark, tint, content)
