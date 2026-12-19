package dev.voxloop.android

import kotlin.math.min

enum class BubblePopoverAnchorSide {
    LEFT,
    RIGHT,
}

data class BubblePopoverPlacement(
    val x: Int,
    val y: Int,
    val maxWidthPx: Int,
    val side: BubblePopoverAnchorSide,
)

data class BubblePopoverLink(
    val label: String,
    val url: String,
)

data class BubblePopoverMessage(
    val messageId: String,
    val senderLabel: String,
    val spokenText: String,
    val links: List<BubblePopoverLink> = emptyList(),
    val pausedForMedia: Boolean = false,
)

/**
 * Pure Kotlin geometry calculator for anchoring the reply text popover cleanly beside the
 * floating PTT bubble without ever clipping off-screen.
 */
object BubblePopoverLayout {

    const val MAX_WIDTH_DP = 296f
    const val RESERVED_HORIZONTAL_DP = 32f
    const val GAP_DP = 10f
    const val MAX_BODY_HEIGHT_DP = 220f
    const val AUTO_DISMISS_MS = 2_000L

    fun computeMaxWidthPx(
        screenWidthPx: Int,
        bubbleSizePx: Int,
        maxPreferredWidthPx: Int,
        reservedHorizontalPx: Int,
        safeLeftPx: Int = 0,
        safeRightPx: Int = screenWidthPx,
    ): Int {
        val safeWidth = (safeRightPx - safeLeftPx).coerceAtLeast(1)
        val besideBubbleBudget = (screenWidthPx - bubbleSizePx - reservedHorizontalPx).coerceAtLeast(1)
        return min(maxPreferredWidthPx.coerceAtLeast(1), min(besideBubbleBudget, safeWidth))
    }

    fun computePlacement(
        screenWidthPx: Int,
        screenHeightPx: Int,
        safeLeftPx: Int,
        safeTopPx: Int,
        safeRightPx: Int,
        safeBottomPx: Int,
        bubbleX: Int,
        bubbleY: Int,
        bubbleSizePx: Int,
        popoverWidthPx: Int,
        popoverHeightPx: Int,
        gapPx: Int,
        maxPreferredWidthPx: Int,
        reservedHorizontalPx: Int,
    ): BubblePopoverPlacement {
        val maxWidthPx = computeMaxWidthPx(
            screenWidthPx = screenWidthPx,
            bubbleSizePx = bubbleSizePx,
            maxPreferredWidthPx = maxPreferredWidthPx,
            reservedHorizontalPx = reservedHorizontalPx,
            safeLeftPx = safeLeftPx,
            safeRightPx = safeRightPx,
        )
        val effectiveWidth = popoverWidthPx.coerceIn(1, maxWidthPx)
        val effectiveHeight = popoverHeightPx.coerceAtLeast(1)

        val bubbleCenterX = bubbleX + bubbleSizePx / 2
        val side = if (bubbleCenterX < screenWidthPx / 2) {
            BubblePopoverAnchorSide.RIGHT
        } else {
            BubblePopoverAnchorSide.LEFT
        }

        val desiredX = when (side) {
            BubblePopoverAnchorSide.RIGHT -> bubbleX + bubbleSizePx + gapPx
            BubblePopoverAnchorSide.LEFT -> bubbleX - gapPx - effectiveWidth
        }

        val minX = safeLeftPx.coerceAtLeast(0)
        val maxX = (safeRightPx - effectiveWidth).coerceAtLeast(minX)
        val clampedX = desiredX.coerceIn(minX, maxX)

        val bubbleCenterY = bubbleY + bubbleSizePx / 2
        val desiredY = bubbleCenterY - effectiveHeight / 2
        val minY = safeTopPx.coerceAtLeast(0)
        val maxY = (safeBottomPx - effectiveHeight).coerceAtLeast(minY)
        val clampedY = desiredY.coerceIn(minY, maxY)

        return BubblePopoverPlacement(
            x = clampedX,
            y = clampedY,
            maxWidthPx = maxWidthPx,
            side = side,
        )
    }
}

enum class PopoverTimerCommand {
    NONE,
    CANCEL,
    SCHEDULE_AUTO_DISMISS,
}

data class PopoverLifecycleState(
    val activeMessageId: String? = null,
    val isSpeaking: Boolean = false,
    val pausedForMedia: Boolean = false,
    val audioFinished: Boolean = false,
)

data class PopoverTransition(
    val state: PopoverLifecycleState,
    val timer: PopoverTimerCommand,
    val shouldDismissView: Boolean = false,
    val visualsChanged: Boolean = false,
)

/**
 * Pure Kotlin state machine for the floating speech balloon's visibility and 2-second
 * post-audio auto-dismiss lifecycle. Handles show/finish race conditions cleanly and
 * prevents indefinite pinning.
 */
class BubblePopoverLifecycleController(
    private val maxRecentlyFinishedIds: Int = DEFAULT_MAX_RECENTLY_FINISHED_IDS,
) {
    private var state = PopoverLifecycleState()
    private var speakingMessageId: String? = null
    private val recentlyFinishedIds = LinkedHashSet<String>()

    fun currentState(): PopoverLifecycleState = state

    fun activeMessageId(): String? = state.activeMessageId

    fun onShowPopover(
        messageId: String,
        expectAudio: Boolean,
        pausedForMedia: Boolean,
    ): PopoverTransition {
        val alreadyFinished = !expectAudio || recentlyFinishedIds.contains(messageId)
        val alreadySpeaking = !alreadyFinished && speakingMessageId == messageId
        val nextState = PopoverLifecycleState(
            activeMessageId = messageId,
            isSpeaking = alreadySpeaking,
            pausedForMedia = pausedForMedia && expectAudio && !alreadyFinished && !alreadySpeaking,
            audioFinished = alreadyFinished,
        )
        state = nextState
        val timer = if (alreadyFinished) {
            PopoverTimerCommand.SCHEDULE_AUTO_DISMISS
        } else {
            PopoverTimerCommand.CANCEL
        }
        return PopoverTransition(
            state = nextState,
            timer = timer,
            visualsChanged = true,
        )
    }

    fun onPlaybackStarted(messageId: String?): PopoverTransition {
        if (messageId != null) {
            speakingMessageId = messageId
            recentlyFinishedIds.remove(messageId)
        }
        val activeId = state.activeMessageId
            ?: return PopoverTransition(state = state, timer = PopoverTimerCommand.NONE)
        if (messageId != null && activeId != messageId) {
            return PopoverTransition(state = state, timer = PopoverTimerCommand.NONE)
        }
        val nextState = state.copy(
            isSpeaking = true,
            audioFinished = false,
            pausedForMedia = false,
        )
        state = nextState
        return PopoverTransition(
            state = nextState,
            timer = PopoverTimerCommand.CANCEL,
            visualsChanged = true,
        )
    }

    fun onPlaybackFinished(messageId: String?): PopoverTransition {
        if (messageId != null) {
            recordFinished(messageId)
            if (speakingMessageId == messageId) {
                speakingMessageId = null
            }
        } else {
            speakingMessageId = null
        }
        val activeId = state.activeMessageId
            ?: return PopoverTransition(state = state, timer = PopoverTimerCommand.NONE)
        if (messageId != null && activeId != messageId) {
            return PopoverTransition(state = state, timer = PopoverTimerCommand.NONE)
        }
        val nextState = state.copy(
            isSpeaking = false,
            audioFinished = true,
            pausedForMedia = false,
        )
        state = nextState
        return PopoverTransition(
            state = nextState,
            timer = PopoverTimerCommand.SCHEDULE_AUTO_DISMISS,
            visualsChanged = true,
        )
    }

    fun onBodyClicked(): PopoverTransition {
        // Never pin indefinitely or cancel the auto-dismiss countdown.
        return PopoverTransition(state = state, timer = PopoverTimerCommand.NONE)
    }

    fun onLinkClicked(): PopoverTransition {
        return onDismiss(messageId = null)
    }

    fun onMediaPausedChanged(pausedForMedia: Boolean): PopoverTransition {
        if (state.activeMessageId == null || state.isSpeaking || state.audioFinished) {
            return PopoverTransition(state = state, timer = PopoverTimerCommand.NONE)
        }
        if (state.pausedForMedia == pausedForMedia) {
            return PopoverTransition(state = state, timer = PopoverTimerCommand.NONE)
        }
        val nextState = state.copy(pausedForMedia = pausedForMedia)
        state = nextState
        return PopoverTransition(
            state = nextState,
            timer = PopoverTimerCommand.NONE,
            visualsChanged = true,
        )
    }

    fun onDismiss(messageId: String? = null): PopoverTransition {
        if (messageId != null && state.activeMessageId != messageId) {
            return PopoverTransition(state = state, timer = PopoverTimerCommand.NONE)
        }
        val hadActive = state.activeMessageId != null
        state = PopoverLifecycleState()
        return PopoverTransition(
            state = state,
            timer = PopoverTimerCommand.CANCEL,
            shouldDismissView = hadActive,
        )
    }

    fun onAutoDismissTimeout(): PopoverTransition {
        if (state.activeMessageId == null || !state.audioFinished) {
            return PopoverTransition(state = state, timer = PopoverTimerCommand.NONE)
        }
        state = PopoverLifecycleState()
        return PopoverTransition(
            state = state,
            timer = PopoverTimerCommand.CANCEL,
            shouldDismissView = true,
        )
    }

    private fun recordFinished(messageId: String) {
        recentlyFinishedIds.remove(messageId)
        recentlyFinishedIds.add(messageId)
        val cap = maxRecentlyFinishedIds.coerceAtLeast(1)
        while (recentlyFinishedIds.size > cap) {
            val oldest = recentlyFinishedIds.iterator().next()
            recentlyFinishedIds.remove(oldest)
        }
    }

    companion object {
        const val DEFAULT_MAX_RECENTLY_FINISHED_IDS = 64
    }
}
