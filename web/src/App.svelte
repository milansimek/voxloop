<script lang="ts">
  import RecordingHud from './components/RecordingHud.svelte';
  import ScreenshotNotice from './components/ScreenshotNotice.svelte';
  import MainApp from './MainApp.svelte';
  import { isRecordingOverlayWindow, isScreenshotNoticeWindow } from './lib/tauri';

  const isOverlayWindow = isRecordingOverlayWindow();
  const isScreenshotOverlay = isScreenshotNoticeWindow();

  if ((isOverlayWindow || isScreenshotOverlay) && typeof document !== 'undefined') {
    document.documentElement.dataset.overlay = 'true';
  }
</script>

{#if isOverlayWindow}
  <RecordingHud />
{:else if isScreenshotOverlay}
  <ScreenshotNotice />
{:else}
  <MainApp />
{/if}
