package dev.voxloop.android

import android.media.AudioAttributes
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ExternalMediaPolicyTest {

    @Test
    fun doesNotSelfTriggerWhenOnlyOurTtsIsPlaying() {
        val onlyOurTts = listOf(
            PlaybackSnapshot(
                usage = AudioAttributes.USAGE_MEDIA,
                contentType = AudioAttributes.CONTENT_TYPE_SPEECH,
            ),
        )
        // Android reports isMusicActive = true for our own USAGE_MEDIA MediaPlayer too;
        // policy must ignore it when ourTtsPlaying == true and only 1 speech stream exists.
        assertFalse(
            ExternalMediaPolicy.isExternalMediaActive(
                configs = onlyOurTts,
                isMusicActive = true,
                ourTtsPlaying = true,
            ),
        )
    }

    @Test
    fun detectsVideoMusicAndGamesWhileOurTtsIsPlaying() {
        val ourTts = PlaybackSnapshot(
            usage = AudioAttributes.USAGE_MEDIA,
            contentType = AudioAttributes.CONTENT_TYPE_SPEECH,
        )

        val youtubeMovie = PlaybackSnapshot(
            usage = AudioAttributes.USAGE_MEDIA,
            contentType = AudioAttributes.CONTENT_TYPE_MOVIE,
        )
        assertTrue(
            ExternalMediaPolicy.isExternalMediaActive(
                configs = listOf(ourTts, youtubeMovie),
                isMusicActive = true,
                ourTtsPlaying = true,
            ),
        )

        val browserUnknownVideo = PlaybackSnapshot(
            usage = AudioAttributes.USAGE_MEDIA,
            contentType = AudioAttributes.CONTENT_TYPE_UNKNOWN,
        )
        assertTrue(
            ExternalMediaPolicy.isExternalMediaActive(
                configs = listOf(ourTts, browserUnknownVideo),
                isMusicActive = true,
                ourTtsPlaying = true,
            ),
        )

        val gameAudio = PlaybackSnapshot(
            usage = AudioAttributes.USAGE_GAME,
            contentType = AudioAttributes.CONTENT_TYPE_UNKNOWN,
        )
        assertTrue(
            ExternalMediaPolicy.isExternalMediaActive(
                configs = listOf(ourTts, gameAudio),
                isMusicActive = true,
                ourTtsPlaying = true,
            ),
        )
    }

    @Test
    fun detectsTwoSimultaneousSpeechStreamsWhileOurTtsIsPlaying() {
        val twoSpeechStreams = listOf(
            PlaybackSnapshot(
                usage = AudioAttributes.USAGE_MEDIA,
                contentType = AudioAttributes.CONTENT_TYPE_SPEECH,
            ),
            PlaybackSnapshot(
                usage = AudioAttributes.USAGE_MEDIA,
                contentType = AudioAttributes.CONTENT_TYPE_SPEECH,
            ),
        )
        assertTrue(
            ExternalMediaPolicy.isExternalMediaActive(
                configs = twoSpeechStreams,
                isMusicActive = true,
                ourTtsPlaying = true,
            ),
        )
    }

    @Test
    fun usesIsMusicActiveWhenIdleAndDoesNotStickOnPausedYoutubeConfig() {
        val pausedYoutube = listOf(
            PlaybackSnapshot(
                usage = AudioAttributes.USAGE_MEDIA,
                contentType = AudioAttributes.CONTENT_TYPE_MOVIE,
            ),
        )
        // Paused YouTube/Chrome AudioTrack lingers in activePlaybackConfigurations while
        // AudioManager.isMusicActive is false -> must return false so TTS never sticks paused.
        assertFalse(
            ExternalMediaPolicy.isExternalMediaActive(
                configs = pausedYoutube,
                isMusicActive = false,
                ourTtsPlaying = false,
            ),
        )

        // When AudioManager.isMusicActive is true and our TTS is idle -> external media is active.
        assertTrue(
            ExternalMediaPolicy.isExternalMediaActive(
                configs = emptyList(),
                isMusicActive = true,
                ourTtsPlaying = false,
            ),
        )
        assertTrue(
            ExternalMediaPolicy.isExternalMediaActive(
                configs = pausedYoutube,
                isMusicActive = true,
                ourTtsPlaying = false,
            ),
        )

        // Even while ourTtsPlaying is true, if isMusicActive is false a lingering config must not stick.
        assertFalse(
            ExternalMediaPolicy.isExternalMediaActive(
                configs = pausedYoutube,
                isMusicActive = false,
                ourTtsPlaying = true,
            ),
        )
    }

    @Test
    fun ignoresNonMediaAudioWhenIdle() {
        val nonMedia = listOf(
            PlaybackSnapshot(
                usage = AudioAttributes.USAGE_NOTIFICATION,
                contentType = AudioAttributes.CONTENT_TYPE_SONIFICATION,
            ),
            PlaybackSnapshot(
                usage = AudioAttributes.USAGE_ASSISTANCE_SONIFICATION,
                contentType = AudioAttributes.CONTENT_TYPE_SONIFICATION,
            ),
        )
        assertFalse(
            ExternalMediaPolicy.isExternalMediaActive(
                configs = nonMedia,
                isMusicActive = false,
                ourTtsPlaying = false,
            ),
        )
    }
}
