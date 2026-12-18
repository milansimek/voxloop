# Keep JavascriptInterface methods used by embedded WebView
-keepclassmembers class dev.voxloop.android.MainActivity$VoxLoopAndroidBridge {
    @android.webkit.JavascriptInterface <methods>;
}
