<script lang="ts">
  import RecordingHud from './components/RecordingHud.svelte';
  import MainApp from './MainApp.svelte';
  import { isRecordingOverlayWindow } from './lib/tauri';

  const isOverlayWindow = isRecordingOverlayWindow();

  if (isOverlayWindow && typeof document !== 'undefined') {
    document.documentElement.dataset.overlay = 'true';
  }
</script>

{#if isOverlayWindow}
  <RecordingHud />
{:else}
  <MainApp />
{/if}
