package dev.lim.app

// Images on their way into a message: what is uploaded of one. The rules have no
// Android in them.

/** The largest image the server keeps. */
const val MaxImage = 20 shl 20

/** A larger one is made smaller first, to be quick over a slow link. */
private const val MaxAsIs = 4 shl 20
private const val MaxSide = 2576
private const val ScaledSide = 2048

private val Kept = mapOf("image/png" to "png", "image/jpeg" to "jpg", "image/gif" to "gif", "image/webp" to "webp")

/** The extension to upload an image under as it is, or null if it has to be encoded again. */
fun asIs(mime: String?, width: Int, height: Int, bytes: Int): String? {
    val extension = Kept[mime] ?: return null
    // Encoding a GIF again would lose its movement.
    if (mime == "image/gif") return extension.takeIf { bytes <= MaxImage }
    return extension.takeIf { bytes <= MaxAsIs && maxOf(width, height) <= MaxSide }
}

/** The size an image is encoded at again: no side longer than [most]. */
fun scaled(width: Int, height: Int, most: Int = ScaledSide): Pair<Int, Int> {
    val side = maxOf(width, height)
    if (side <= most) return width to height
    return maxOf(1, width * most / side) to maxOf(1, height * most / side)
}
