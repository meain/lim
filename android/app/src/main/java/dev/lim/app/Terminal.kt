package dev.lim.app

// What a terminal shows and what its keys send. No Android here.

import org.json.JSONArray
import org.json.JSONObject

/** Bits of [Run.flags], as in lim-proto's `style`. */
object Flags {
    const val BOLD = 1
    const val ITALIC = 2
    const val UNDERLINE = 4
    const val STRIKE = 8
    const val INVERSE = 16
    const val DIM = 32
    /** The run is one character two cells wide. */
    const val WIDE = 64
}

sealed interface TermColor {
    /** One of the 256 terminal colours; the first 16 follow the theme. */
    data class Indexed(val index: Int) : TermColor
    data class Rgb(val rgb: Int) : TermColor
}

/** Text in one style, starting at a column. A null colour is the default one. */
data class Run(val col: Int, val text: String, val fg: TermColor? = null, val bg: TermColor? = null, val flags: Int = 0)

data class Line(val runs: List<Run>)

data class Cursor(val row: Int, val col: Int, /** block, bar or underline. */ val shape: String)

data class Screen(
    val cols: Int,
    val lines: List<Line>,
    /** Null when hidden. */
    val cursor: Cursor?,
    val appCursor: Boolean,
    /** Lines of scrollback above the screen. */
    val history: Int,
    val bracketedPaste: Boolean = false,
)

private fun color(value: Any?): TermColor? = when (value) {
    is Number -> TermColor.Indexed(value.toInt())
    is JSONArray -> TermColor.Rgb((value.getInt(0) shl 16) or (value.getInt(1) shl 8) or value.getInt(2))
    else -> null
}

private fun line(o: JSONObject) = Line(
    o.optJSONArray("runs").objects().map {
        Run(it.getInt("col"), it.getString("text"), color(it.opt("fg")), color(it.opt("bg")), it.optInt("flags"))
    },
)

fun lines(json: String): List<Line> = JSONArray(json).objects().map(::line)

fun screen(json: String): Screen {
    val o = JSONObject(json)
    return Screen(
        o.getInt("cols"),
        o.optJSONArray("lines").objects().map(::line),
        o.optJSONObject("cursor")?.let { Cursor(it.getInt("row"), it.getInt("col"), it.getString("shape")) },
        o.optJSONObject("modes")?.optBoolean("app_cursor") == true,
        o.optInt("history"),
        o.optJSONObject("modes")?.optBoolean("bracketed_paste") == true,
    )
}

/** Down to the last line in use, so that the empty rows under it take no room. */
fun used(lines: List<Line>, cursor: Cursor? = null): List<Line> =
    lines.take(maxOf(lines.indexOfLast { it.runs.isNotEmpty() } + 1, cursor?.let { it.row + 1 } ?: 0))

private fun isMark(c: Int) = c in 0x300..0x36f || c == 0x200d || c in 0xfe00..0xfe0f

/**
 * The parts of a run to draw, each with its column. A font's other glyphs need
 * not be a cell wide, so anything but ASCII is placed a character at a time.
 */
fun pieces(run: Run): List<Pair<Int, String>> {
    if (run.flags and Flags.WIDE != 0 || run.text.all { it in ' '..'~' }) return listOf(run.col to run.text)
    val parts = mutableListOf<Pair<Int, String>>()
    for (c in run.text.codePoints().toArray()) {
        val text = String(Character.toChars(c))
        val last = parts.lastOrNull()
        if (last != null && isMark(c)) parts[parts.lastIndex] = last.first to last.second + text
        else parts.add(run.col + parts.size to text)
    }
    return parts
}

/** 0xRRGGBB, the same table as lim-desktop's. */
fun ansi(index: Int, dark: Boolean): Int {
    fun level(v: Int) = if (v == 0) 0 else 55 + 40 * v
    return when {
        index < 16 -> (if (dark) DARK else LIGHT)[index]
        index < 232 -> (index - 16).let { (level(it / 36) shl 16) or (level(it / 6 % 6) shl 8) or level(it % 6) }
        else -> (8 + 10 * (index - 232)) * 0x010101
    }
}

private val LIGHT = intArrayOf(
    0x1c1d1f, 0xb42318, 0x1a7f37, 0x8a5a00, 0x2f5fd0, 0x8b3fb3, 0x0e7490, 0x8a9099, 0x5b6068,
    0xd1372b, 0x21924a, 0x9a6700, 0x4171e0, 0xa04fca, 0x1186a5, 0xb6bac1,
)
private val DARK = intArrayOf(
    0x5b6068, 0xff8a80, 0x7ee2a8, 0xf2c879, 0x86a8ff, 0xd8a6f5, 0x7dd3e8, 0xd5d7db, 0x8d929a,
    0xffa59d, 0x9ff0bf, 0xffdc9a, 0xa8c0ff, 0xe8c3fc, 0xa3e6f5, 0xffffff,
)

enum class Key { Esc, Tab, Up, Down, Left, Right, Home, End, PageUp, PageDown }

/** The bytes of a key of the key bar, as xterm sends them. */
fun keyData(key: Key, ctrl: Boolean, appCursor: Boolean): String {
    fun page(code: Int) = if (ctrl) "\u001b[$code;5~" else "\u001b[$code~"
    // Arrows, Home and End share one shape.
    fun arrow(letter: Char) = when {
        ctrl -> "\u001b[1;5$letter"
        appCursor -> "\u001bO$letter"
        else -> "\u001b[$letter"
    }
    return when (key) {
        Key.Esc -> "\u001b"
        Key.Tab -> "\t"
        Key.Up -> arrow('A')
        Key.Down -> arrow('B')
        Key.Right -> arrow('C')
        Key.Left -> arrow('D')
        Key.Home -> arrow('H')
        Key.End -> arrow('F')
        Key.PageUp -> page(5)
        Key.PageDown -> page(6)
    }
}

/** Pasted text, with its newlines as the Enter key, as lim-desktop sends it. */
fun pasted(text: String, bracketed: Boolean): String {
    val lines = text.replace("\r\n", "\r").replace('\n', '\r')
    // Or the text could end the paste early and be run as typed.
    return if (bracketed) "\u001b[200~" + lines.replace("\u001b", "") + "\u001b[201~" else lines
}

/** The rows as text, to select and copy. */
fun plainText(lines: List<Line>): String = lines.joinToString("\n") { line ->
    buildString {
        var col = 0
        for (run in line.runs.sortedBy { it.col }) {
            while (col < run.col) {
                append(' ')
                col++
            }
            append(run.text)
            col += if (run.flags and Flags.WIDE != 0) 2 else run.text.codePointCount(0, run.text.length)
        }
    }.trimEnd()
}

/** What Control and a typed character send, or null when there is no such key. */
fun control(c: Char): String? {
    val code = when (val lower = if (c in 'A'..'Z') c.lowercaseChar() else c) {
        ' ' -> 0
        '/' -> 0x1f
        in 'a'..'z', '[', '\\', ']', '^', '_', '@' -> lower.code and 0x1f
        else -> return null
    }
    return code.toChar().toString()
}

/** The first character [after] has that [before] does not, when it grew. */
fun typed(before: String, after: String): Char? =
    if (after.length <= before.length) null else after[before.commonPrefixWith(after).length]

/** Why a terminal is not running, or null while it is. */
fun ended(node: Node): String? = when (node.status) {
    "exited" -> when (val code = exitCode(node)) {
        null -> "Stopped"
        0 -> "Exited"
        else -> "Exited with $code"
    }
    "lost" -> "Lost when the server stopped"
    else -> null
}

/** The same in a word, for the tree. A clean exit says nothing there. */
fun endedTag(node: Node): String? = when (node.status) {
    "exited" -> when (val code = exitCode(node)) {
        null -> "stopped"
        0 -> null
        else -> "exit $code"
    }
    "lost" -> "lost"
    else -> null
}

private fun exitCode(node: Node) = node.kind.optJSONObject("status")?.str("code")?.toIntOrNull()
