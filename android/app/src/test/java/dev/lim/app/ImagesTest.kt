package dev.lim.app

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ImagesTest {
    @Test
    fun onlyWhatTheServerKeepsAndASmallOneGoesAsItIs() {
        assertEquals("png", asIs("image/png", 1080, 2340, 1 shl 20))
        assertEquals("jpg", asIs("image/jpeg", 2000, 1500, 3 shl 20))
        assertNull(asIs("image/jpeg", 8000, 6000, 3 shl 20))
        assertNull(asIs("image/jpeg", 2000, 1500, 9 shl 20))
        assertNull(asIs("image/heic", 100, 100, 1000))
        assertNull(asIs(null, 100, 100, 1000))
        // A GIF moves, so it is not encoded again.
        assertEquals("gif", asIs("image/gif", 4000, 4000, 9 shl 20))
        assertNull(asIs("image/gif", 10, 10, MaxImage + 1))
    }

    @Test
    fun aLargeImageIsScaledByItsLongerSide() {
        assertEquals(2048 to 1536, scaled(8000, 6000))
        assertEquals(1536 to 2048, scaled(6000, 8000))
        assertEquals(100 to 50, scaled(100, 50))
        assertEquals(512 to 1, scaled(4000, 2, 512))
    }

    @Test
    fun anImageIsUploadedByName() {
        val command = JSONObject(Commands.attach("a.png", "aGk="))
        assertEquals("attach", command.getString("type"))
        assertEquals("a.png", command.getString("name"))
        assertEquals("aGk=", command.getString("data"))
    }
}
