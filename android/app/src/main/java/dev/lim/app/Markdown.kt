package dev.lim.app

// Just enough markdown to read notes and messages: blocks and three inline marks.

enum class BlockKind { Paragraph, Heading, Bullet, Code }

/** [start] and [end] are byte offsets in the UTF-8 source, which anchors use. */
data class Block(
    val kind: BlockKind,
    val text: String,
    val source: String,
    val start: Int,
    val end: Int,
    val level: Int = 0,
    /** What follows the marks on the first line of a fence. */
    val info: String = "",
) {
    /** Whether an agent drafted this to be sent elsewhere. */
    val isLetter get() = kind == BlockKind.Code && info.substringBefore(' ') == "draft"
}

private val HEADING = Regex("""^(#{1,6})\s+(.*)""")
/** At least three marks. A fence ends with as many or more, and nothing else. */
private val FENCE = Regex("""^ {0,3}(`{3,}|~{3,})\s*(.*?)\s*$""")

/** The marks and info of a line that opens a fence. */
private fun fence(line: String): Pair<String, String>? {
    val (marks, info) = FENCE.find(line)?.destructured ?: return null
    // Backticks after them make it code in a line of text.
    return if (marks[0] == '`' && '`' in info) null else marks to info
}

private val BULLET = Regex("""^(\s*)(?:[-*+]|(\d+\.))\s+(.*)""")

fun blocks(markdown: String): List<Block> {
    val out = mutableListOf<Block>()
    val lines = markdown.split('\n')
    // Char offset of each line.
    val at = lines.runningFold(0) { sum, line -> sum + line.length + 1 }
    var bytes = 0
    var chars = 0
    fun byteAt(index: Int): Int {
        bytes += markdown.substring(chars, index).toByteArray().size
        chars = index
        return bytes
    }
    fun add(kind: BlockKind, text: String, from: Int, to: Int, level: Int = 0, info: String = "") {
        val begin = at[from]
        val finish = at[to] + lines[to].length
        out += Block(kind, text, markdown.substring(begin, finish), byteAt(begin), byteAt(finish), level, info)
    }
    fun plain(line: String) =
        line.isNotBlank() && fence(line) == null && !HEADING.matches(line) && !BULLET.matches(line)

    var i = 0
    while (i < lines.size) {
        val line = lines[i]
        val heading = HEADING.find(line)
        val bullet = BULLET.find(line)
        val fence = fence(line)
        when {
            line.isBlank() -> i++
            fence != null -> {
                val (marks, info) = fence
                fun ends(line: String) = fence(line)?.let { (m, i) -> m.startsWith(marks) && i.isEmpty() } == true
                var end = i + 1
                while (end < lines.size && !ends(lines[end])) end++
                val last = minOf(end, lines.size - 1)
                add(BlockKind.Code, lines.subList(i + 1, end).joinToString("\n"), i, last, info = info)
                i = last + 1
            }
            heading != null -> {
                add(BlockKind.Heading, heading.groupValues[2], i, i, heading.groupValues[1].length)
                i++
            }
            bullet != null -> {
                val (indent, number, rest) = bullet.destructured
                val mark = when {
                    rest.startsWith("[ ] ") -> "☐  " + rest.drop(4)
                    rest.startsWith("[x] ", ignoreCase = true) -> "☑  " + rest.drop(4)
                    else -> number.ifEmpty { "•" } + "  " + rest
                }
                add(BlockKind.Bullet, mark, i, i, indent.length / 2)
                i++
            }
            else -> {
                var end = i
                while (end + 1 < lines.size && plain(lines[end + 1])) end++
                add(BlockKind.Paragraph, lines.subList(i, end + 1).joinToString(" "), i, end)
                i = end + 1
            }
        }
    }
    return out
}

enum class Style { Plain, Bold, Italic, Code }

data class Span(val text: String, val style: Style)

private val INLINE = Regex("""`([^`]+)`|\*\*([^*]+)\*\*|(?<![*\w])\*([^*\s][^*]*)\*(?![*\w])""")

fun spans(text: String): List<Span> {
    val out = mutableListOf<Span>()
    var from = 0
    for (match in INLINE.findAll(text)) {
        if (match.range.first > from) out += Span(text.substring(from, match.range.first), Style.Plain)
        val (code, bold, italic) = match.destructured
        out += when {
            code.isNotEmpty() -> Span(code, Style.Code)
            bold.isNotEmpty() -> Span(bold, Style.Bold)
            else -> Span(italic, Style.Italic)
        }
        from = match.range.last + 1
    }
    if (from < text.length) out += Span(text.substring(from), Style.Plain)
    return out
}
