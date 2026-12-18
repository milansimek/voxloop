package dev.voxloop.android

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class OemPermissionHelperTest {

    @Test
    fun detectsXiaomiRedmiAndPocoCaseInsensitively() {
        assertTrue(OemPermissionHelper.isXiaomiFamily("Xiaomi", "Xiaomi"))
        assertTrue(OemPermissionHelper.isXiaomiFamily("xiaomi", "POCO"))
        assertTrue(OemPermissionHelper.isXiaomiFamily("Xiaomi", "Redmi"))
        assertTrue(OemPermissionHelper.isXiaomiFamily("POCO", "poco"))
        assertTrue(OemPermissionHelper.isXiaomiFamily("Unknown", "Redmi"))
        assertTrue(OemPermissionHelper.isXiaomiFamily("  Xiaomi Inc. ", null))
        assertTrue(OemPermissionHelper.isXiaomiFamily(null, "POCO F6"))
    }

    @Test
    fun doesNotFlagOtherManufacturersOrBlankValues() {
        assertFalse(OemPermissionHelper.isXiaomiFamily("Google", "google"))
        assertFalse(OemPermissionHelper.isXiaomiFamily("samsung", "samsung"))
        assertFalse(OemPermissionHelper.isXiaomiFamily("Lenovo", "Lenovo"))
        assertFalse(OemPermissionHelper.isXiaomiFamily("OnePlus", "OnePlus"))
        assertFalse(OemPermissionHelper.isXiaomiFamily("", ""))
        assertFalse(OemPermissionHelper.isXiaomiFamily(null, null))
    }
}
