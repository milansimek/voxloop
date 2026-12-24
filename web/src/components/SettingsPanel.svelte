<script lang="ts">
  import { onMount } from 'svelte';
  import {
    canOpenNativeAndroidSettings,
    hasFullAndroidSettingsBridge,
    openAndroidNativeSettings,
    readAndroidNativeLiveTargetPreview,
    readAndroidNativeSettings,
    requestAndroidPermission,
    writeAndroidNativeSetting,
    type AndroidBargeInMode,
    type AndroidNativeSettingKey,
    type AndroidNativeSettings,
    type AndroidPermissionKind,
  } from '../lib/androidBridge';
  import { applyDictionaryClient, normalizeDictionaryKey } from '../lib/dictionary';
  import { findVoicePreset, type VoxLoopStore } from '../lib/store.svelte';
  import { formatSttEngineName } from '../lib/sttEngine';
  import {
    BLUETOOTH_WAKE_OPTIONS,
    DEFAULT_UI_ZOOM,
    HANDS_FREE_SENSITIVITY_OPTIONS,
    HANDS_FREE_SILENCE_OPTIONS,
    MAX_DICTIONARY_ENTRIES,
    MAX_DICTIONARY_FROM_CHARS,
    MAX_DICTIONARY_TO_CHARS,
    MAX_UI_ZOOM,
    MIN_UI_ZOOM,
    PLAYBACK_RATES,
    UI_ZOOM_STEP,
    type BluetoothWakeMs,
    type DeviceInfo,
    type DictionaryEntry,
    type HandsFreeSensitivity,
    type HandsFreeSilenceMs,
    type LinuxHotkeyBackend,
    type MonitorInfo,
    type PlaybackRate,
    type PopoverSize,
    type PreviewSecs,
    type PttKey,
    type RecordingIndicatorMode,
    type RoutableSession,
    type SpeakerVerifyResponse,
    type ThemeMode,
    type VoiceProviderPreference,
  } from '../lib/types';
  import { recordWavClip } from '../lib/vad.svelte';
  import VoiceControlPanel from './VoiceControlPanel.svelte';

  type SettingsCategoryId = 'general' | 'capture' | 'dictionary' | 'voices' | 'server';

  const SETTINGS_TAB_STORAGE_KEY = 'voxloop.settings_tab';
  const VALID_CATEGORIES: readonly SettingsCategoryId[] = [
    'general',
    'capture',
    'dictionary',
    'voices',
    'server',
  ];

  const MAX_SPEAKER_SAMPLES = 20;
  const SPEAKER_ENROLL_MS = 6000;
  const SPEAKER_VERIFY_MS = 4000;
  const SPEAKER_MIN_EARLY_STOP_MS = 1500;

  let {
    store,
    uiZoom = DEFAULT_UI_ZOOM,
    onSetUiZoom,
  }: {
    store: VoxLoopStore;
    uiZoom?: number;
    onSetUiZoom?: (zoom: number) => void;
  } = $props();

  function readInitialTab(): SettingsCategoryId {
    if (store.desktopRuntime && !store.baseUrl) {
      return 'server';
    }
    if (typeof window !== 'undefined') {
      try {
        const stored = window.sessionStorage.getItem(SETTINGS_TAB_STORAGE_KEY);
        if (stored && (VALID_CATEGORIES as readonly string[]).includes(stored)) {
          return stored as SettingsCategoryId;
        }
      } catch {
        // Ignore storage read errors
      }
    }
    return 'general';
  }

  let activeTab = $state<SettingsCategoryId>(readInitialTab());
  let contentPaneEl = $state<HTMLDivElement | null>(null);

  let serverUrlDraft = $state('');
  let defaultTargetDraft = $state('');
  let lastNonZeroVolume = $state(1);

  let androidBridgeFull = $state(false);
  let androidLegacySettingsAvailable = $state(false);
  let androidSettings = $state<AndroidNativeSettings | null>(null);
  let androidLiveTargetPreview = $state<boolean | null>(null);

  let speakerCaptureMode = $state<'idle' | 'enroll' | 'verify'>('idle');
  let speakerRemainingMs = $state(0);
  let speakerDurationMs = $state(0);
  let speakerCaptureLevel = $state(0);
  let speakerCaptureError = $state<string | null>(null);
  let speakerVerifyResult = $state<SpeakerVerifyResponse | null>(null);
  let speakerCaptureAbort: AbortController | null = null;
  let speakerFinishAbort: AbortController | null = null;

  let dictFromDraft = $state('');
  let dictToDraft = $state('');
  let dictEditingIndex = $state<number | null>(null);
  let dictEditFromDraft = $state('');
  let dictEditToDraft = $state('');
  let dictFormError = $state<string | null>(null);
  let dictBuiltinExpanded = $state(false);
  let dictTestPhrase = $state('');

  const volumePct = $derived(Math.round(store.settings.volume * 100));
  const uiZoomPct = $derived(Math.round(uiZoom * 100));
  const canZoomOut = $derived(uiZoom > MIN_UI_ZOOM + 0.001);
  const canZoomIn = $derived(uiZoom < MAX_UI_ZOOM - 0.001);

  const speakerCountdownSec = $derived(Math.max(1, Math.ceil(speakerRemainingMs / 1000)));
  const speakerElapsedMs = $derived(Math.max(0, speakerDurationMs - speakerRemainingMs));
  const speakerCanStopEarly = $derived(
    speakerCaptureMode !== 'idle' && speakerElapsedMs >= SPEAKER_MIN_EARLY_STOP_MS,
  );
  const speakerBusy = $derived(
    store.speakerLoading || store.speakerSaving || speakerCaptureMode !== 'idle',
  );
  const speakerEnrolled = $derived(Boolean(store.speakerStatus?.enrolled));
  const speakerSampleCount = $derived(store.speakerStatus?.sample_count ?? 0);
  const speakerModelReady = $derived(Boolean(store.speakerStatus?.model_ready));
  const speakerEnabled = $derived(Boolean(store.speakerStatus?.enabled));
  const speakerApplyToPtt = $derived(Boolean(store.speakerStatus?.apply_to_ptt));
  const speakerThreshold = $derived(store.speakerStatus?.threshold ?? 0.52);

  const dictBusy = $derived(store.dictionaryLoading || store.dictionarySaving);
  const dictConfig = $derived(store.dictionaryConfig);
  const dictEnabled = $derived(Boolean(dictConfig?.enabled));
  const dictUseBuiltin = $derived(Boolean(dictConfig?.use_builtin_dev_terms));
  const dictEntries = $derived(dictConfig?.entries ?? []);
  const dictEnabledCustomCount = $derived(dictEntries.filter((entry) => entry.enabled).length);
  const dictBuiltinCount = $derived(store.dictionaryBuiltinEntries.length);
  const dictActiveTotalCount = $derived(
    dictEnabled ? dictEnabledCustomCount + (dictUseBuiltin ? dictBuiltinCount : 0) : 0,
  );
  const dictTestOutput = $derived.by(() => {
    if (!dictTestPhrase || !dictConfig) return dictTestPhrase;
    return applyDictionaryClient(dictTestPhrase, dictConfig, store.dictionaryBuiltinEntries);
  });
  const dictTestChanged = $derived(
    dictTestPhrase.trim().length > 0 && dictTestOutput !== dictTestPhrase,
  );

  const showAndroidLegacyBanner = $derived(
    store.nativeAndroidRuntime && !androidBridgeFull && androidLegacySettingsAvailable,
  );

  const effectiveRemoteOpen = $derived(
    androidBridgeFull && androidSettings
      ? androidSettings.allowRemoteOpen
      : store.settings.allowRemoteOpen,
  );

  const effectiveSilenceMs = $derived.by((): number => {
    if (androidBridgeFull && androidSettings) {
      return androidSettings.silenceTimeoutMs;
    }
    return store.settings.handsFreeSilenceMs;
  });

  const effectiveVadSensitivity = $derived.by((): HandsFreeSensitivity => {
    if (androidBridgeFull && androidSettings) {
      return androidSettings.vadSensitivity;
    }
    return store.settings.handsFreeSensitivity;
  });

  const effectiveLiveTargetPreview = $derived(
    store.nativeAndroidRuntime && androidLiveTargetPreview !== null
      ? androidLiveTargetPreview
      : store.settings.liveTargetPreview,
  );

  const VOICE_PROVIDER_OPTIONS: ReadonlyArray<{
    value: VoiceProviderPreference;
    label: string;
    shortLabel: string;
    hint: string;
  }> = [
    {
      value: 'all',
      label: 'All',
      shortLabel: 'All',
      hint: 'Agents may pick or auto-assign from all available voice providers',
    },
    {
      value: 'google_chirp',
      label: 'Google Chirp 3: HD',
      shortLabel: 'Chirp 3',
      hint: 'Restrict agent voice selection and auto-assignment to Google Cloud Chirp 3: HD',
    },
    {
      value: 'local',
      label: 'Local Qwen3-TTS',
      shortLabel: 'Qwen3',
      hint: 'Restrict agent voice selection and auto-assignment to local Qwen3-TTS voices',
    },
  ];

  const activeProviderPrefPill = $derived(
    store.preferredVoiceProvider === 'google_chirp'
      ? 'Chirp 3: HD'
      : store.preferredVoiceProvider === 'local'
        ? 'Qwen3-TTS'
        : null,
  );

  const activeProviderPrefNote = $derived(
    store.preferredVoiceProvider === 'google_chirp'
      ? 'Agents restricted to Google Chirp 3: HD. You can still audition all voices below.'
      : store.preferredVoiceProvider === 'local'
        ? 'Agents restricted to Local Qwen3-TTS. You can still audition all voices below.'
        : null,
  );

  const voiceCountTotal = $derived(
    store.voicePresets.length || store.serverConfig?.voices.length || 0,
  );

  const chirpVoiceCount = $derived(
    store.voicePresets.reduce(
      (count, preset) => count + (preset.id.toLowerCase().includes('-chirp3-hd-') ? 1 : 0),
      0,
    ),
  );

  const qwenVoiceCount = $derived(Math.max(0, store.voicePresets.length - chirpVoiceCount));

  const mainVoiceLabel = $derived(
    findVoicePreset(store.voicePresets, store.activeDefaultVoice)?.label ??
      store.activeDefaultVoice ??
      'Per-agent',
  );

  const introVoiceLabel = $derived(
    store.isIntroMuted
      ? 'Muted'
      : (findVoicePreset(store.voicePresets, store.rememberedIntroVoice)?.label ??
          store.rememberedIntroVoice),
  );

  const engineHealthTiles = $derived.by(() => {
    const cfg = store.serverConfig;
    const sttRaw = cfg?.stt_engine?.trim() ?? '';
    const ttsRaw = (store.voiceTtsProvider ?? cfg?.tts_provider ?? '').toLowerCase();
    const hasChirp = ttsRaw.includes('chirp') || ttsRaw.includes('google') || chirpVoiceCount > 0;
    const hasQwen =
      ttsRaw.includes('openai_compat') || ttsRaw.includes('qwen') || qwenVoiceCount > 0;

    return [
      {
        id: 'stt',
        name: formatSttEngineName(sttRaw),
        role: 'Speech-to-text',
        state: sttRaw ? ('ready' as const) : ('offline' as const),
        statusText: sttRaw ? 'Ready' : cfg ? 'Configured' : 'Unknown',
        detail: sttRaw || 'Waiting for server',
      },
      {
        id: 'speaker',
        name: 'CAM++',
        role: 'Speaker voice lock',
        state: store.speakerStatus
          ? speakerModelReady
            ? ('ready' as const)
            : ('loading' as const)
          : store.speakerUnavailable
            ? ('offline' as const)
            : ('loading' as const),
        statusText: store.speakerStatus
          ? speakerModelReady
            ? speakerEnabled
              ? 'Active'
              : 'Ready'
            : 'Loading'
          : store.speakerUnavailable
            ? 'Unavailable'
            : 'Checking',
        detail: store.speakerStatus
          ? speakerEnrolled
            ? `${speakerSampleCount}/${MAX_SPEAKER_SAMPLES} samples enrolled`
            : 'No voiceprint yet'
          : 'Speaker verification',
      },
      {
        id: 'cloud-tts',
        name: 'Chirp 3: HD',
        role: 'Cloud TTS',
        state: hasChirp ? ('ready' as const) : ('muted' as const),
        statusText: hasChirp ? 'Ready' : 'Not active',
        detail:
          chirpVoiceCount > 0
            ? `${chirpVoiceCount} HD voices`
            : hasChirp
              ? 'Enabled on server'
              : 'Local voices only',
      },
      {
        id: 'local-tts',
        name: 'Qwen3-TTS',
        role: 'Local TTS',
        state: hasQwen ? ('ready' as const) : ('muted' as const),
        statusText: hasQwen ? 'Ready' : 'Not active',
        detail:
          qwenVoiceCount > 0
            ? `${qwenVoiceCount} local voices`
            : hasQwen
              ? 'Local synthesis ready'
              : 'Cloud voices only',
      },
    ];
  });

  const androidPermissionRows = $derived.by(() => {
    const perms = androidSettings?.permissions;
    if (!perms) return [];
    return [
      {
        kind: 'mic' as AndroidPermissionKind,
        label: 'Microphone',
        desc: 'Required for hands-free listening and Push-to-Talk recording.',
        granted: perms.mic,
        optional: false,
      },
      {
        kind: 'notifications' as AndroidPermissionKind,
        label: 'Notifications',
        desc: 'Delivers agent questions and replies while the app is in the background.',
        granted: perms.notifications,
        optional: false,
      },
      {
        kind: 'battery' as AndroidPermissionKind,
        label: 'Battery optimization',
        desc: 'Allows the background listener to stay alive without Android pausing it.',
        granted: perms.battery,
        optional: false,
      },
      {
        kind: 'overlay' as AndroidPermissionKind,
        label: 'Display over other apps',
        desc: 'Enables the Floating PTT Bubble and quick reply popover on top of other apps.',
        granted: perms.overlay,
        optional: false,
      },
      {
        kind: 'screenCapture' as AndroidPermissionKind,
        label: 'Screenshots folder (1-tap & voice)',
        desc: 'Choose only your Screenshots folder (e.g. DCIM/Screenshots or Pictures/Screenshots) — VoxLoop never accesses other photos.',
        granted: Boolean(perms.screenCapture),
        optional: true,
      },
    ];
  });

  const missingAndroidPermCount = $derived(
    androidPermissionRows.filter((row) => !row.optional && !row.granted).length,
  );

  const strictnessPresets: Array<{ value: number; label: string }> = [
    { value: 0.42, label: 'Relaxed (0.42)' },
    { value: 0.52, label: 'Balanced (0.52)' },
    { value: 0.62, label: 'Strict (0.62)' },
  ];

  const activeStrictnessValue = $derived.by(() => {
    let closest = strictnessPresets[1].value;
    let bestDiff = Number.POSITIVE_INFINITY;
    for (const preset of strictnessPresets) {
      const diff = Math.abs(preset.value - speakerThreshold);
      if (diff < bestDiff) {
        bestDiff = diff;
        closest = preset.value;
      }
    }
    return closest;
  });

  const handsFreeSilenceOptions: Array<{ value: HandsFreeSilenceMs; label: string }> =
    HANDS_FREE_SILENCE_OPTIONS.map((ms) => ({
      value: ms,
      label: `${(ms / 1000).toFixed(1)}s`,
    }));

  const androidBargeInOptions: ReadonlyArray<{ value: AndroidBargeInMode; label: string }> = [
    { value: 'headphones', label: 'Headphones only' },
    { value: 'always', label: 'Always' },
    { value: 'off', label: 'Off' },
  ];

  const handsFreeSensitivityOptions: Array<{ value: HandsFreeSensitivity; label: string }> =
    HANDS_FREE_SENSITIVITY_OPTIONS.map((level) => ({
      value: level,
      label:
        level === 'very_low'
          ? 'Very Low'
          : level === 'low'
            ? 'Low'
            : level === 'high'
              ? 'High'
              : 'Medium',
    }));

  const previewOptions: Array<{ value: PreviewSecs; label: string }> = [
    { value: 0, label: '0s' },
    { value: 2, label: '2s' },
    { value: 5, label: '5s' },
    { value: 10, label: '10s' },
    { value: -1, label: 'Manual' },
  ];

  const speedOptions: Array<{ value: PlaybackRate; label: string }> = PLAYBACK_RATES.map(
    (rate) => ({
      value: rate,
      label: rate === 1 ? '1.0×' : `${rate}×`,
    }),
  );

  const wakeOptions: Array<{ value: BluetoothWakeMs; label: string }> = BLUETOOTH_WAKE_OPTIONS.map(
    (ms) => ({
      value: ms,
      label: ms === 0 ? 'Off' : ms >= 1000 ? `${ms / 1000}s` : `${ms}ms`,
    }),
  );

  const themeOptions: Array<{ value: ThemeMode; label: string }> = [
    { value: 'system', label: 'System' },
    { value: 'light', label: 'Light' },
    { value: 'dark', label: 'Dark' },
  ];

  const popoverSizeOptions: Array<{ value: PopoverSize; label: string }> = [
    { value: 'small', label: 'Small' },
    { value: 'medium', label: 'Medium' },
    { value: 'large', label: 'Large' },
  ];

  const recordingIndicatorOptions: Array<{ value: RecordingIndicatorMode; label: string }> = [
    { value: 'pill', label: 'Tiny pill' },
    { value: 'compact', label: 'Compact bar' },
    { value: 'full', label: 'Full window' },
  ];

  const evdevKeys: PttKey[] = ['RightAlt', 'RightCtrl', 'RightShift', 'Pause', 'F13'];
  const windowsKeys: PttKey[] = [
    'RightAlt',
    'RightShift',
    'RightCtrl',
    'F8',
    'F13',
    'Pause',
    'Ctrl+Shift+Space',
  ];
  const macosKeys: PttKey[] = ['Ctrl+Shift+Space', 'F8', 'F13'];

  const categoryMeta = $derived.by(() => {
    const connState = store.connectionState;
    return [
      {
        id: 'general' as SettingsCategoryId,
        label: 'General',
        shortLabel: 'General',
        subtitle: 'Theme, playback & chat',
        heading: 'General',
        description: 'Appearance, audio playback, chat view, and browser link handling on this device.',
        badge: null as string | null,
        badgeTone: 'neutral' as 'neutral' | 'ok' | 'warn' | 'accent',
        dotState: null as 'connected' | 'connecting' | 'offline' | null,
      },
      {
        id: 'capture' as SettingsCategoryId,
        label: 'Mic & Capture',
        shortLabel: 'Mic & Capture',
        subtitle: 'Hands-free & voice lock',
        heading: 'Mic & Capture',
        description: 'Continuous listening, transcript delivery, speaker voice lock, and capture shortcuts.',
        badge: speakerEnabled ? 'Lock on' : null,
        badgeTone: 'ok' as 'neutral' | 'ok' | 'warn' | 'accent',
        dotState: speakerEnabled ? ('connected' as const) : null,
      },
      {
        id: 'dictionary' as SettingsCategoryId,
        label: 'Dictionary',
        shortLabel: 'Dictionary',
        subtitle: 'STT rules & tester',
        heading: 'Custom STT Dictionary',
        description: 'Correct recurring speech-to-text mishearings on exact word boundaries and test phrases live.',
        badge: dictConfig ? (dictEnabled ? String(dictActiveTotalCount) : 'Off') : null,
        badgeTone: (dictEnabled ? 'neutral' : 'neutral') as 'neutral' | 'ok' | 'warn' | 'accent',
        dotState: null,
      },
      {
        id: 'voices' as SettingsCategoryId,
        label: 'Voices & Routing',
        shortLabel: 'Voices',
        subtitle: 'Presets & dispatch',
        heading: 'Voices & Routing',
        description: 'Preferred speech provider, voice auditioning, and default agent routing.',
        badge: activeProviderPrefPill
          ? activeProviderPrefPill === 'Chirp 3: HD'
            ? 'Chirp'
            : 'Qwen3'
          : voiceCountTotal > 0
            ? String(voiceCountTotal)
            : null,
        badgeTone: (activeProviderPrefPill ? 'accent' : 'neutral') as
          | 'neutral'
          | 'ok'
          | 'warn'
          | 'accent',
        dotState: null,
      },
      {
        id: 'server' as SettingsCategoryId,
        label: 'Server & Devices',
        shortLabel: 'Server',
        subtitle: androidBridgeFull ? 'Health, devices & perms' : 'Health & connected devices',
        heading: 'Server & Devices',
        description: 'Server endpoint, live speech engine health, connected devices, and notifications.',
        badge:
          missingAndroidPermCount > 0
            ? `${missingAndroidPermCount} req`
            : store.connectedDevices.length > 0
              ? String(store.connectedDevices.length)
              : null,
        badgeTone: (missingAndroidPermCount > 0 ? 'warn' : 'neutral') as
          | 'neutral'
          | 'ok'
          | 'warn'
          | 'accent',
        dotState:
          connState === 'connected'
            ? ('connected' as const)
            : connState === 'offline'
              ? ('offline' as const)
              : ('connecting' as const),
      },
    ];
  });

  const activeCategory = $derived(
    categoryMeta.find((item) => item.id === activeTab) ?? categoryMeta[0],
  );

  function selectTab(tab: SettingsCategoryId) {
    activeTab = tab;
    if (typeof window !== 'undefined') {
      try {
        window.sessionStorage.setItem(SETTINGS_TAB_STORAGE_KEY, tab);
      } catch {
        // Ignore storage write errors
      }
    }
    if (contentPaneEl) {
      contentPaneEl.scrollTop = 0;
    }
  }

  function refreshAndroidBridgeState() {
    const full = hasFullAndroidSettingsBridge();
    androidBridgeFull = full;
    androidLegacySettingsAvailable = canOpenNativeAndroidSettings();
    if (full) {
      androidSettings = readAndroidNativeSettings();
    } else {
      androidSettings = null;
    }
    if (store.nativeAndroidRuntime) {
      store.refreshAndroidBargeInMode();
      const nativePreview = readAndroidNativeLiveTargetPreview();
      androidLiveTargetPreview = nativePreview;
      if (nativePreview !== null && nativePreview !== store.settings.liveTargetPreview) {
        store.updateSettings({ liveTargetPreview: nativePreview });
      }
    } else {
      androidLiveTargetPreview = null;
    }
  }

  function updateNativeSetting(
    key: AndroidNativeSettingKey,
    value: boolean | number | string,
    toastText?: string,
  ) {
    const ok = writeAndroidNativeSetting(key, value);
    if (ok) {
      androidSettings = readAndroidNativeSettings();
      if (toastText) {
        store.showToast(toastText, 'ok');
      }
    } else {
      store.showToast('Could not update Android setting.', 'error');
    }
  }

  function handleSetRemoteOpen(allow: boolean) {
    store.updateSettings({ allowRemoteOpen: allow });
    if (androidBridgeFull) {
      updateNativeSetting('allowRemoteOpen', allow);
    }
  }

  function handleSetSilenceTimeout(ms: HandsFreeSilenceMs) {
    store.updateSettings({ handsFreeSilenceMs: ms });
    if (androidBridgeFull) {
      updateNativeSetting('silenceTimeoutMs', ms);
    }
  }

  function handleSetVadSensitivity(level: HandsFreeSensitivity) {
    store.updateSettings({ handsFreeSensitivity: level });
    if (androidBridgeFull) {
      updateNativeSetting('vadSensitivity', level);
    }
  }

  function handleSetLiveTargetPreview(enabled: boolean) {
    store.updateSettings({ liveTargetPreview: enabled });
    if (store.nativeAndroidRuntime) {
      androidLiveTargetPreview = readAndroidNativeLiveTargetPreview() ?? enabled;
    }
  }

  function handleRequestAndroidPermission(kind: AndroidPermissionKind) {
    requestAndroidPermission(kind);
    window.setTimeout(() => {
      refreshAndroidBridgeState();
    }, 600);
  }

  function handleOpenLegacyAndroidSettings() {
    openAndroidNativeSettings();
  }

  function openSessionsView() {
    store.settingsOpen = false;
    store.setActiveTab('sessions');
  }

  $effect(() => {
    serverUrlDraft = store.settings.serverUrl;
  });

  $effect(() => {
    defaultTargetDraft = store.defaultDispatchTarget ?? '';
  });

  $effect(() => {
    if (store.settings.volume > 0) {
      lastNonZeroVolume = store.settings.volume;
    }
  });

  onMount(() => {
    refreshAndroidBridgeState();

    if (store.canCompose) {
      void store.refreshSessions();
      void store.loadSpeakerStatus();
      void store.loadDictionary();
      if (store.voicePresets.length === 0 && !store.voicesLoading) {
        void store.loadVoicesCatalog();
      }
    }
    if (store.desktopRuntime) {
      void store.refreshPttStatus();
      void store.refreshMonitors();
      void store.refreshRemoteWindowControl();
    }

    const onWindowRefresh = () => {
      if (document.visibilityState === 'hidden') return;
      refreshAndroidBridgeState();
    };
    window.addEventListener('focus', onWindowRefresh);
    document.addEventListener('visibilitychange', onWindowRefresh);
    window.addEventListener('voxloop:native-settings-changed', onWindowRefresh);

    return () => {
      window.removeEventListener('focus', onWindowRefresh);
      document.removeEventListener('visibilitychange', onWindowRefresh);
      window.removeEventListener('voxloop:native-settings-changed', onWindowRefresh);
      if (speakerCaptureAbort) {
        speakerCaptureAbort.abort();
        speakerCaptureAbort = null;
      }
      speakerFinishAbort = null;
      store.speakerRecordingActive = false;
    };
  });

  async function runSpeakerCapture(mode: 'enroll' | 'verify') {
    if (!store.canCompose || speakerBusy) return;
    speakerCaptureError = null;
    if (mode === 'enroll') {
      speakerVerifyResult = null;
    }

    const durationMs = mode === 'enroll' ? SPEAKER_ENROLL_MS : SPEAKER_VERIFY_MS;
    const abortController = new AbortController();
    const finishController = new AbortController();
    speakerCaptureAbort = abortController;
    speakerFinishAbort = finishController;
    speakerCaptureMode = mode;
    speakerDurationMs = durationMs;
    speakerRemainingMs = durationMs;
    speakerCaptureLevel = 0;
    store.speakerRecordingActive = true;

    try {
      const wavBlob = await recordWavClip(durationMs, {
        signal: abortController.signal,
        finishSignal: finishController.signal,
        onProgress: (remaining, level) => {
          speakerRemainingMs = remaining;
          speakerCaptureLevel = level;
        },
      });
      speakerCaptureMode = 'idle';
      speakerCaptureLevel = 0;
      store.speakerRecordingActive = false;

      if (mode === 'enroll') {
        await store.enrollSpeaker(wavBlob);
      } else {
        const result = await store.verifySpeaker(wavBlob);
        if (result) {
          speakerVerifyResult = result;
        }
      }
    } catch (err) {
      if (err instanceof DOMException && err.name === 'AbortError') {
        return;
      }
      const msg = err instanceof Error ? err.message : 'Microphone capture failed.';
      speakerCaptureError =
        msg.includes('Permission') || msg.includes('NotAllowed')
          ? 'Microphone permission denied. Allow microphone access to record your voice sample.'
          : msg;
    } finally {
      if (speakerCaptureAbort === abortController) {
        speakerCaptureAbort = null;
      }
      if (speakerFinishAbort === finishController) {
        speakerFinishAbort = null;
      }
      speakerCaptureMode = 'idle';
      speakerDurationMs = 0;
      speakerRemainingMs = 0;
      speakerCaptureLevel = 0;
      store.speakerRecordingActive = false;
    }
  }

  function finishSpeakerCaptureEarly() {
    if (!speakerCanStopEarly || !speakerFinishAbort) return;
    speakerFinishAbort.abort();
  }

  function cancelSpeakerCapture() {
    if (speakerCaptureAbort) {
      speakerCaptureAbort.abort();
      speakerCaptureAbort = null;
    }
    speakerFinishAbort = null;
  }

  async function handleClearVoiceprint() {
    const ok = await store.deleteSpeakerProfile();
    if (ok) {
      speakerVerifyResult = null;
      speakerCaptureError = null;
    }
  }

  function validateDictionaryPair(from: string, to: string): string | null {
    if (!from || !to) {
      return 'Enter both the misheard phrase and its replacement.';
    }
    if (Array.from(from).length > MAX_DICTIONARY_FROM_CHARS) {
      return `Heard phrase must be ${MAX_DICTIONARY_FROM_CHARS} characters or fewer.`;
    }
    if (Array.from(to).length > MAX_DICTIONARY_TO_CHARS) {
      return `Replacement must be ${MAX_DICTIONARY_TO_CHARS} characters or fewer.`;
    }
    return null;
  }

  async function handleAddDictionaryRule(ev: SubmitEvent) {
    ev.preventDefault();
    if (!dictConfig || dictBusy) return;
    dictFormError = null;

    const from = dictFromDraft.trim();
    const to = dictToDraft.trim();
    const err = validateDictionaryPair(from, to);
    if (err) {
      dictFormError = err;
      return;
    }

    const normKey = normalizeDictionaryKey(from);
    const existingIdx = dictEntries.findIndex(
      (entry) => normalizeDictionaryKey(entry.from) === normKey,
    );

    let nextEntries: DictionaryEntry[];
    let toastMsg: string;
    if (existingIdx >= 0) {
      nextEntries = dictEntries.map((entry, idx) =>
        idx === existingIdx ? { from, to, enabled: true } : entry,
      );
      toastMsg = `Updated rule "${from}" → "${to}".`;
    } else {
      if (dictEntries.length >= MAX_DICTIONARY_ENTRIES) {
        dictFormError = `Custom dictionary is limited to ${MAX_DICTIONARY_ENTRIES} rules.`;
        return;
      }
      nextEntries = [...dictEntries, { from, to, enabled: true }];
      toastMsg = `Added rule "${from}" → "${to}".`;
    }

    const ok = await store.saveDictionary({ entries: nextEntries }, toastMsg);
    if (ok) {
      dictFromDraft = '';
      dictToDraft = '';
    }
  }

  function beginEditDictionaryRule(index: number) {
    const entry = dictEntries[index];
    if (!entry) return;
    dictFormError = null;
    dictEditingIndex = index;
    dictEditFromDraft = entry.from;
    dictEditToDraft = entry.to;
  }

  function cancelEditDictionaryRule() {
    dictEditingIndex = null;
    dictEditFromDraft = '';
    dictEditToDraft = '';
    dictFormError = null;
  }

  async function handleSaveEditedDictionaryRule(ev: SubmitEvent) {
    ev.preventDefault();
    if (dictEditingIndex === null || !dictConfig || dictBusy) return;
    dictFormError = null;

    const from = dictEditFromDraft.trim();
    const to = dictEditToDraft.trim();
    const err = validateDictionaryPair(from, to);
    if (err) {
      dictFormError = err;
      return;
    }

    const normKey = normalizeDictionaryKey(from);
    const duplicateIdx = dictEntries.findIndex(
      (entry, idx) => idx !== dictEditingIndex && normalizeDictionaryKey(entry.from) === normKey,
    );
    if (duplicateIdx >= 0) {
      dictFormError = `Another rule already matches "${from}".`;
      return;
    }

    const targetIdx = dictEditingIndex;
    const nextEntries = dictEntries.map((entry, idx) =>
      idx === targetIdx ? { ...entry, from, to } : entry,
    );
    const ok = await store.saveDictionary(
      { entries: nextEntries },
      `Updated rule "${from}" → "${to}".`,
    );
    if (ok) {
      cancelEditDictionaryRule();
    }
  }

  async function handleToggleDictionaryRule(index: number) {
    if (!dictConfig || dictBusy) return;
    dictFormError = null;
    const nextEntries = dictEntries.map((entry, idx) =>
      idx === index ? { ...entry, enabled: !entry.enabled } : entry,
    );
    await store.saveDictionary({ entries: nextEntries });
  }

  async function handleRemoveDictionaryRule(index: number) {
    if (!dictConfig || dictBusy) return;
    dictFormError = null;
    if (dictEditingIndex === index) {
      cancelEditDictionaryRule();
    } else if (dictEditingIndex !== null && index < dictEditingIndex) {
      dictEditingIndex -= 1;
    }
    const target = dictEntries[index];
    const nextEntries = dictEntries.filter((_, idx) => idx !== index);
    await store.saveDictionary(
      { entries: nextEntries },
      target ? `Removed rule "${target.from}".` : 'Removed dictionary rule.',
    );
  }

  function selectPreferredVoiceProvider(pref: VoiceProviderPreference): void {
    if (
      !store.canCompose ||
      store.voicesSaving ||
      store.voiceModelSwitching ||
      pref === store.preferredVoiceProvider
    ) {
      return;
    }
    void store.setPreferredVoiceProvider(pref);
  }

  function describeMonitorPositions(monitors: MonitorInfo[]): Map<string, string> {
    const labels = new Map<string, string>();
    if (monitors.length <= 1) return labels;

    const centerX = (m: MonitorInfo) => m.x + Math.max(1, m.width) * 0.5;
    const centerY = (m: MonitorInfo) => m.y + Math.max(1, m.height) * 0.5;

    const ordered = [...monitors].sort(
      (a, b) => centerY(a) - centerY(b) || centerX(a) - centerX(b) || a.name.localeCompare(b.name),
    );

    const rows: Array<{ minY: number; maxY: number; items: MonitorInfo[] }> = [];
    for (const m of ordered) {
      const top = m.y;
      const bot = m.y + Math.max(1, m.height);
      const match = rows.find((row) => {
        const overlap = Math.max(0, Math.min(bot, row.maxY) - Math.max(top, row.minY));
        const minH = Math.max(1, Math.min(bot - top, row.maxY - row.minY));
        return overlap / minH >= 0.35;
      });
      if (match) {
        match.minY = Math.min(match.minY, top);
        match.maxY = Math.max(match.maxY, bot);
        match.items.push(m);
      } else {
        rows.push({ minY: top, maxY: bot, items: [m] });
      }
    }

    rows.sort(
      (a, b) =>
        a.items.reduce((s, m) => s + centerY(m), 0) / a.items.length -
        b.items.reduce((s, m) => s + centerY(m), 0) / b.items.length,
    );

    const numRows = rows.length;
    rows.forEach((row, rowIdx) => {
      row.items.sort(
        (a, b) => centerX(a) - centerX(b) || a.y - b.y || a.name.localeCompare(b.name),
      );
      const prefix =
        numRows === 1
          ? null
          : numRows === 2
            ? rowIdx === 0
              ? 'Top'
              : 'Bottom'
            : numRows === 3
              ? rowIdx === 0
                ? 'Top'
                : rowIdx === 1
                  ? 'Mid'
                  : 'Bottom'
              : `Row ${rowIdx + 1}`;
      const numCols = row.items.length;
      row.items.forEach((m, colIdx) => {
        let label: string;
        if (!prefix) {
          if (numCols === 2) label = colIdx === 0 ? 'Left' : 'Right';
          else if (numCols === 3) label = colIdx === 0 ? 'Left' : colIdx === 1 ? 'Center' : 'Right';
          else if (numCols === 4)
            label = colIdx === 0 ? 'Left' : colIdx === 1 ? 'Mid-L' : colIdx === 2 ? 'Mid-R' : 'Right';
          else label = `#${colIdx + 1}`;
        } else if (numCols === 1) {
          label = prefix;
        } else if (numCols === 2) {
          label = `${prefix}-${colIdx === 0 ? 'L' : 'R'}`;
        } else if (numCols === 3) {
          label = colIdx === 0 ? `${prefix}-L` : colIdx === 1 ? prefix : `${prefix}-R`;
        } else if (numCols === 4) {
          label = `${prefix} ${colIdx === 0 ? 'L' : colIdx === 1 ? 'ML' : colIdx === 2 ? 'MR' : 'R'}`;
        } else {
          label = `${prefix} #${colIdx + 1}`;
        }
        labels.set(m.name, label);
      });
    });

    return labels;
  }

  const monitorPositionLabels = $derived(describeMonitorPositions(store.monitors));

  function formatDeviceVersion(dev: DeviceInfo): string | null {
    const raw = dev.app_version?.trim();
    if (!raw) return null;
    const label = raw.startsWith('v') || raw.startsWith('V') ? raw : `v${raw}`;
    if (
      typeof dev.version_code === 'number' &&
      Number.isFinite(dev.version_code) &&
      dev.version_code > 0
    ) {
      return `${label} (${dev.version_code})`;
    }
    return label;
  }

  function formatMonitorTooltip(m: MonitorInfo, posLabel: string | undefined): string {
    const parts: string[] = [m.is_primary ? `${m.name} (Primary)` : m.name];
    if (posLabel) parts.push(posLabel);
    parts.push(`${m.width}×${m.height} at (${m.x}, ${m.y})`);
    const scalePct = Math.round((m.scale > 0 ? m.scale : 1) * 100);
    if (scalePct !== 100) parts.push(`${scalePct}%`);
    return parts.join(' · ');
  }

  function formatQuickPickLabel(session: RoutableSession): string | null {
    const rawNick = session.nickname?.trim() ?? '';
    if (rawNick) {
      return rawNick;
    }
    const rawTitle = session.title?.trim() ?? '';
    if (rawTitle) {
      const prefix = rawTitle.split(/\s+(?:[—–|·:]|-)\s+|:\s+/)[0]?.trim() ?? '';
      if (prefix.length >= 2 && prefix.length <= 32) {
        return prefix;
      }
      if (rawTitle.length <= 32) {
        return rawTitle;
      }
    }
    const rawProject = session.project?.trim() ?? '';
    if (rawProject) {
      if (/^[a-z0-9][a-z0-9_-]*$/.test(rawProject)) {
        return rawProject
          .split(/[-_]+/)
          .filter(Boolean)
          .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
          .join(' ');
      }
      return rawProject;
    }
    const rawPeer = session.peer?.trim() ?? '';
    return rawPeer || null;
  }

  const defaultTargetQuickPicks = $derived.by(() => {
    const labels: string[] = [];
    const seen = new Set<string>();
    for (const session of store.sessions) {
      const label = formatQuickPickLabel(session);
      if (!label) continue;
      const key = label.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      labels.push(label);
    }
    return labels;
  });

  function saveDefaultTarget(ev: SubmitEvent) {
    ev.preventDefault();
    const trimmed = defaultTargetDraft.trim();
    void store.setDefaultDispatchTarget(trimmed || null);
  }

  function clearDefaultTarget() {
    defaultTargetDraft = '';
    void store.setDefaultDispatchTarget(null);
  }

  function pickDefaultTarget(label: string) {
    defaultTargetDraft = label;
    void store.setDefaultDispatchTarget(label);
  }

  function handleVolumeInput(ev: Event) {
    const target = ev.currentTarget as HTMLInputElement;
    const pct = Number(target.value);
    if (!Number.isFinite(pct)) return;
    store.updateSettings({ volume: Math.max(0, Math.min(100, pct)) / 100 });
  }

  function toggleMute() {
    if (store.settings.volume > 0) {
      lastNonZeroVolume = store.settings.volume;
      store.updateSettings({ volume: 0 });
    } else {
      store.updateSettings({ volume: lastNonZeroVolume > 0 ? lastNonZeroVolume : 1 });
    }
  }

  function saveServerUrl(ev: SubmitEvent) {
    ev.preventDefault();
    store.updateSettings({ serverUrl: serverUrlDraft.trim() });
  }

  function setLinuxBackend(backend: LinuxHotkeyBackend) {
    const nextKey: PttKey =
      backend === 'portal'
        ? 'Ctrl+Shift+Space'
        : evdevKeys.includes(store.settings.pttKey)
          ? store.settings.pttKey
          : 'RightAlt';
    store.updateSettings({
      linuxHotkeyBackend: backend,
      pttKey: nextKey,
    });
  }
</script>

<section class="vi-settings-layout" aria-label="Settings">
  <!-- Mobile / Portrait Sticky Top Bar + Wrapped Pill Strip (< 820px) -->
  <div class="vi-settings-topbar">
    <div class="vi-settings-topbar-row">
      <h2 class="vi-settings-topbar-title">Settings</h2>
      <button
        type="button"
        class="vi-mini-btn"
        onclick={() => (store.settingsOpen = false)}
      >
        Done
      </button>
    </div>
    <div class="vi-settings-pillstrip" role="tablist" aria-label="Settings categories">
      {#each categoryMeta as cat (cat.id)}
        <button
          type="button"
          role="tab"
          class="vi-settings-pill"
          aria-selected={activeTab === cat.id}
          onclick={() => selectTab(cat.id)}
        >
          <span class="vi-settings-nav-icon" aria-hidden="true">
            {#if cat.id === 'general'}
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <line x1="4" y1="21" x2="4" y2="14" />
                <line x1="4" y1="10" x2="4" y2="3" />
                <line x1="12" y1="21" x2="12" y2="12" />
                <line x1="12" y1="8" x2="12" y2="3" />
                <line x1="20" y1="21" x2="20" y2="16" />
                <line x1="20" y1="12" x2="20" y2="3" />
                <line x1="1" y1="14" x2="7" y2="14" />
                <line x1="9" y1="8" x2="15" y2="8" />
                <line x1="17" y1="16" x2="23" y2="16" />
              </svg>
            {:else if cat.id === 'capture'}
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z" />
                <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
                <line x1="12" y1="19" x2="12" y2="23" />
                <line x1="8" y1="23" x2="16" y2="23" />
              </svg>
            {:else if cat.id === 'dictionary'}
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20" />
                <path d="M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z" />
                <line x1="9" y1="7" x2="16" y2="7" />
                <line x1="9" y1="11" x2="14" y2="11" />
              </svg>
            {:else if cat.id === 'voices'}
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
                <path d="M15.54 8.46a5 5 0 0 1 0 7.07" />
                <path d="M19.07 4.93a10 10 0 0 1 0 14.14" />
              </svg>
            {:else}
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <rect x="2" y="3" width="20" height="7" rx="2" />
                <rect x="2" y="14" width="20" height="7" rx="2" />
                <line x1="6" y1="6.5" x2="6.01" y2="6.5" />
                <line x1="6" y1="17.5" x2="6.01" y2="17.5" />
              </svg>
            {/if}
          </span>
          <span>{cat.shortLabel}</span>
          {#if cat.dotState}
            <span class="vi-conn-dot" data-state={cat.dotState} aria-hidden="true"></span>
          {/if}
          {#if cat.badge}
            <span class="vi-settings-pill-badge" data-tone={cat.badgeTone}>{cat.badge}</span>
          {/if}
        </button>
      {/each}
    </div>
  </div>

  <!-- Landscape Tablet / Desktop Sticky Left Category Rail (>= 820px) -->
  <aside class="vi-settings-rail" aria-label="Settings navigation">
    <div class="vi-settings-rail-head">
      <h2>Settings</h2>
      <button
        type="button"
        class="vi-mini-btn"
        onclick={() => (store.settingsOpen = false)}
      >
        Done
      </button>
    </div>

    <div class="vi-settings-nav" role="tablist" aria-orientation="vertical" aria-label="Settings categories">
      {#each categoryMeta as cat (cat.id)}
        <button
          type="button"
          role="tab"
          class="vi-settings-nav-item"
          aria-selected={activeTab === cat.id}
          onclick={() => selectTab(cat.id)}
        >
          <span class="vi-settings-nav-icon" aria-hidden="true">
            {#if cat.id === 'general'}
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <line x1="4" y1="21" x2="4" y2="14" />
                <line x1="4" y1="10" x2="4" y2="3" />
                <line x1="12" y1="21" x2="12" y2="12" />
                <line x1="12" y1="8" x2="12" y2="3" />
                <line x1="20" y1="21" x2="20" y2="16" />
                <line x1="20" y1="12" x2="20" y2="3" />
                <line x1="1" y1="14" x2="7" y2="14" />
                <line x1="9" y1="8" x2="15" y2="8" />
                <line x1="17" y1="16" x2="23" y2="16" />
              </svg>
            {:else if cat.id === 'capture'}
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z" />
                <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
                <line x1="12" y1="19" x2="12" y2="23" />
                <line x1="8" y1="23" x2="16" y2="23" />
              </svg>
            {:else if cat.id === 'dictionary'}
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20" />
                <path d="M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z" />
                <line x1="9" y1="7" x2="16" y2="7" />
                <line x1="9" y1="11" x2="14" y2="11" />
              </svg>
            {:else if cat.id === 'voices'}
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
                <path d="M15.54 8.46a5 5 0 0 1 0 7.07" />
                <path d="M19.07 4.93a10 10 0 0 1 0 14.14" />
              </svg>
            {:else}
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <rect x="2" y="3" width="20" height="7" rx="2" />
                <rect x="2" y="14" width="20" height="7" rx="2" />
                <line x1="6" y1="6.5" x2="6.01" y2="6.5" />
                <line x1="6" y1="17.5" x2="6.01" y2="17.5" />
              </svg>
            {/if}
          </span>
          <span class="vi-settings-nav-copy">
            <span class="vi-settings-nav-top">
              <span class="vi-settings-nav-label">{cat.label}</span>
              {#if cat.badge || cat.dotState}
                <span class="vi-settings-nav-meta">
                  {#if cat.dotState}
                    <span class="vi-conn-dot" data-state={cat.dotState} aria-hidden="true"></span>
                  {/if}
                  {#if cat.badge}
                    <span class="vi-settings-nav-badge" data-tone={cat.badgeTone}>{cat.badge}</span>
                  {/if}
                </span>
              {/if}
            </span>
            <span class="vi-settings-nav-sub">{cat.subtitle}</span>
          </span>
        </button>
      {/each}
    </div>

    <div class="vi-settings-rail-foot">
      <div class="vi-settings-rail-device">
        <span class="vi-settings-rail-device-label">{store.deviceLabel}</span>
        {#if store.serverConfig?.version}
          <code class="vi-settings-rail-version">v{store.serverConfig.version}</code>
        {/if}
      </div>
    </div>
  </aside>

  <!-- Right Fluid Content Pane -->
  <div class="vi-settings-pane" bind:this={contentPaneEl} role="tabpanel" aria-label={activeCategory.heading}>
    <div class="vi-settings-pane-inner">
      <header class="vi-settings-section-head">
        <div>
          <h3>{activeCategory.heading}</h3>
          <p>{activeCategory.description}</p>
        </div>
        {#if activeTab === 'voices'}
          <button
            type="button"
            class="vi-mini-btn"
            onclick={openSessionsView}
          >
            Open Sessions
          </button>
        {/if}
      </header>

      <!-- ================================================================
           1. GENERAL
           ================================================================ -->
      {#if activeTab === 'general'}
        <div class="vi-settings-grid">
          {#if showAndroidLegacyBanner}
            <div class="vi-setting-card vi-setting-card-wide vi-android-fallback-card">
              <div class="vi-android-fallback-row">
                <div class="vi-setting-label">
                  <strong>Android device controls</strong>
                  <span>Manage the floating PTT bubble, media pause, and Android system permissions.</span>
                </div>
                <button
                  type="button"
                  class="vi-mini-btn send"
                  onclick={handleOpenLegacyAndroidSettings}
                >
                  Open Android Device Settings (Bubble, Video Pause, Permissions)
                </button>
              </div>
            </div>
          {/if}

          <div class="vi-setting-card">
            <div class="vi-setting-label">
              <strong>Appearance</strong>
              <span>Match your system theme or pin light or dark surfaces.</span>
            </div>
            <div class="vi-seg" role="group" aria-label="Theme mode">
              {#each themeOptions as opt}
                <button
                  type="button"
                  aria-pressed={store.settings.theme === opt.value}
                  onclick={() => store.updateSettings({ theme: opt.value })}
                >
                  {opt.label}
                </button>
              {/each}
            </div>

            {#if store.desktopRuntime}
              <div class="vi-monitor-section">
                <div class="vi-monitor-head">
                  <span>Interface scale</span>
                  {#if uiZoomPct !== 100}
                    <button
                      type="button"
                      class="vi-mini-btn"
                      onclick={() => onSetUiZoom?.(DEFAULT_UI_ZOOM)}
                    >
                      Reset
                    </button>
                  {/if}
                </div>
                <div class="vi-zoom-row">
                  <div class="vi-zoom-stepper" role="group" aria-label="Interface scale">
                    <button
                      type="button"
                      class="vi-zoom-btn"
                      disabled={!canZoomOut}
                      aria-label="Zoom out interface"
                      title="Zoom out (Ctrl+-)"
                      onclick={() => onSetUiZoom?.(uiZoom - UI_ZOOM_STEP)}
                    >
                      −
                    </button>
                    <span class="vi-zoom-value" aria-live="polite">{uiZoomPct}%</span>
                    <button
                      type="button"
                      class="vi-zoom-btn"
                      disabled={!canZoomIn}
                      aria-label="Zoom in interface"
                      title="Zoom in (Ctrl++)"
                      onclick={() => onSetUiZoom?.(uiZoom + UI_ZOOM_STEP)}
                    >
                      +
                    </button>
                  </div>
                  <span class="vi-sub-row">Ctrl++ / Ctrl+− / Ctrl+0</span>
                </div>
              </div>
            {/if}
          </div>

          <div class="vi-setting-card">
            <div class="vi-setting-label">
              <strong>Keep screen on</strong>
              <span>Prevent the display from sleeping while VoxLoop is open.</span>
            </div>
            <div class="vi-seg" role="group" aria-label="Keep screen on">
              <button
                type="button"
                aria-pressed={store.keepScreenOn}
                onclick={() => store.setKeepScreenOn(true)}
              >
                On
              </button>
              <button
                type="button"
                aria-pressed={!store.keepScreenOn}
                onclick={() => store.setKeepScreenOn(false)}
              >
                Off
              </button>
            </div>
          </div>

          <div class="vi-setting-card">
            <div class="vi-setting-label">
              <strong>Playback & auto-play</strong>
              <span>Control automatic playback and output volume on this device.</span>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Auto-play incoming audio</span>
                {#if !androidBridgeFull && store.isDnd}
                  <span class="vi-status-pill notify">DND active</span>
                {/if}
              </div>
              {#if androidBridgeFull && androidSettings}
                <div class="vi-seg" role="group" aria-label="Auto-play incoming audio on Android">
                  <button
                    type="button"
                    aria-pressed={androidSettings.autoPlayAudio}
                    onclick={() => {
                      if (!androidSettings?.autoPlayAudio) {
                        updateNativeSetting('autoPlayAudio', true, 'Auto-play enabled.');
                      }
                    }}
                  >
                    On
                  </button>
                  <button
                    type="button"
                    aria-pressed={!androidSettings.autoPlayAudio}
                    onclick={() => {
                      if (androidSettings?.autoPlayAudio) {
                        updateNativeSetting('autoPlayAudio', false, 'Auto-play turned off.');
                      }
                    }}
                  >
                    Off
                  </button>
                </div>
              {:else}
                <div class="vi-seg" role="group" aria-label="Auto-play incoming audio on this device">
                  <button
                    type="button"
                    aria-pressed={store.isActiveSpeaker}
                    disabled={!store.canCompose}
                    onclick={() => {
                      if (!store.isActiveSpeaker) {
                        void store.toggleActiveSpeaker();
                      }
                    }}
                  >
                    Play here
                  </button>
                  <button
                    type="button"
                    aria-pressed={!store.isActiveSpeaker}
                    disabled={!store.canCompose}
                    onclick={() => {
                      if (store.isActiveSpeaker) {
                        void store.toggleActiveSpeaker();
                      }
                    }}
                  >
                    Silent
                  </button>
                </div>
              {/if}
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Playback volume</span>
              </div>
              <div class="vi-volume-control">
                <button
                  type="button"
                  class="vi-volume-mute-btn"
                  data-muted={volumePct === 0}
                  aria-pressed={volumePct === 0}
                  aria-label={volumePct === 0 ? 'Unmute playback volume' : 'Mute playback volume'}
                  title={volumePct === 0 ? 'Unmute' : 'Mute'}
                  onclick={toggleMute}
                >
                  {#if volumePct === 0}
                    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
                      <line x1="23" y1="9" x2="17" y2="15" />
                      <line x1="17" y1="9" x2="23" y2="15" />
                    </svg>
                  {:else if volumePct < 50}
                    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
                      <path d="M15.54 8.46a5 5 0 0 1 0 7.07" />
                    </svg>
                  {:else}
                    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
                      <path d="M15.54 8.46a5 5 0 0 1 0 7.07" />
                      <path d="M19.07 4.93a10 10 0 0 1 0 14.14" />
                    </svg>
                  {/if}
                </button>
                <input
                  type="range"
                  class="vi-volume-slider"
                  min="0"
                  max="100"
                  step="5"
                  value={volumePct}
                  style={`--vi-vol-pct: ${volumePct}%`}
                  aria-label="Audio playback volume"
                  aria-valuetext={`${volumePct}%`}
                  oninput={handleVolumeInput}
                />
                <span class="vi-volume-pct" data-muted={volumePct === 0}>{volumePct}%</span>
              </div>
            </div>
          </div>

          <div class="vi-setting-card">
            <div class="vi-setting-label">
              <strong>Speed & Bluetooth wake-up</strong>
              <span>Pitch-preserved playback rate and speaker wake pulse to prevent clipped first words.</span>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Playback speed</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Audio playback speed">
                {#each speedOptions as opt}
                  <button
                    type="button"
                    aria-pressed={store.settings.playbackRate === opt.value}
                    onclick={() => store.updateSettings({ playbackRate: opt.value })}
                  >
                    {opt.label}
                  </button>
                {/each}
              </div>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Bluetooth wake delay</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Bluetooth speaker wake-up delay">
                {#each wakeOptions as opt}
                  <button
                    type="button"
                    aria-pressed={store.settings.bluetoothWakeMs === opt.value}
                    onclick={() => store.updateSettings({ bluetoothWakeMs: opt.value })}
                  >
                    {opt.label}
                  </button>
                {/each}
              </div>
            </div>
          </div>

          <div class="vi-setting-card">
            <div class="vi-setting-label">
              <strong>Chat view</strong>
              <span>Control when the open Chat thread switches automatically on this device.</span>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Follow my sent messages</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Follow my sent messages">
                <button
                  type="button"
                  aria-pressed={store.settings.chatFollowOutgoing}
                  onclick={() => store.updateSettings({ chatFollowOutgoing: true })}
                >
                  On
                </button>
                <button
                  type="button"
                  aria-pressed={!store.settings.chatFollowOutgoing}
                  onclick={() => store.updateSettings({ chatFollowOutgoing: false })}
                >
                  Off
                </button>
              </div>
              <span class="vi-sub-row">
                Switch the open Chat thread to the target session whenever you send a voice or text message from this device.
              </span>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Follow incoming agent messages</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Follow incoming agent messages">
                <button
                  type="button"
                  aria-pressed={store.settings.chatFollowIncoming}
                  onclick={() => store.updateSettings({ chatFollowIncoming: true })}
                >
                  On
                </button>
                <button
                  type="button"
                  aria-pressed={!store.settings.chatFollowIncoming}
                  onclick={() => store.updateSettings({ chatFollowIncoming: false })}
                >
                  Off
                </button>
              </div>
              <span class="vi-sub-row">
                Switch the open Chat thread to the sender when a new agent message arrives. Off by default so agents do not interrupt what you are reading.
              </span>
            </div>
          </div>

          <div class="vi-setting-card">
            <div class="vi-setting-label">
              <strong>Remote browser open</strong>
              <span>When you ask an agent to open a link in your browser, open it directly or show a clickable prompt instead.</span>
            </div>
            <div class="vi-seg" role="group" aria-label="Remote browser open behavior">
              <button
                type="button"
                aria-pressed={effectiveRemoteOpen}
                onclick={() => handleSetRemoteOpen(true)}
              >
                Auto-open
              </button>
              <button
                type="button"
                aria-pressed={!effectiveRemoteOpen}
                onclick={() => handleSetRemoteOpen(false)}
              >
                Notify only
              </button>
            </div>
          </div>

          {#if androidBridgeFull && androidSettings}
            <div class="vi-setting-card vi-setting-card-wide">
              <div class="vi-speaker-head">
                <div class="vi-setting-label">
                  <strong>Android background service</strong>
                  <span>Keeps real-time agent alerts and background audio active while the screen is locked or you use other apps.</span>
                </div>
                <div class="vi-speaker-pills">
                  <span class="vi-status-pill {androidSettings.backgroundServiceEnabled ? 'replied' : 'notify'}">
                    {androidSettings.backgroundServiceEnabled ? 'Running' : 'Stopped'}
                  </span>
                </div>
              </div>
              <div class="vi-seg" role="group" aria-label="Android background service">
                <button
                  type="button"
                  aria-pressed={androidSettings.backgroundServiceEnabled}
                  onclick={() => {
                    if (!androidSettings?.backgroundServiceEnabled) {
                      updateNativeSetting('backgroundServiceEnabled', true, 'Background service enabled.');
                    }
                  }}
                >
                  On
                </button>
                <button
                  type="button"
                  aria-pressed={!androidSettings.backgroundServiceEnabled}
                  onclick={() => {
                    if (androidSettings?.backgroundServiceEnabled) {
                      updateNativeSetting('backgroundServiceEnabled', false, 'Background service paused.');
                    }
                  }}
                >
                  Off
                </button>
              </div>
            </div>
          {/if}

          {#if store.desktopRuntime}
            <div class="vi-setting-card vi-setting-card-wide">
              <div class="vi-setting-label">
                <strong>Desktop window style</strong>
                <span>Tray popover hides on click-outside; floating window stays open and can move freely.</span>
              </div>

              <div class="vi-two-col-sub">
                <div class="vi-monitor-section">
                  <div class="vi-monitor-head">
                    <span>Window mode</span>
                  </div>
                  <div class="vi-seg" role="group" aria-label="Window style">
                    <button
                      type="button"
                      aria-pressed={store.settings.windowMode === 'popover'}
                      onclick={() => void store.setWindowMode('popover')}
                    >
                      Tray popover
                    </button>
                    <button
                      type="button"
                      aria-pressed={store.settings.windowMode === 'floating'}
                      onclick={() => void store.setWindowMode('floating')}
                    >
                      Floating window
                    </button>
                  </div>
                </div>

                <div class="vi-monitor-section">
                  <div class="vi-monitor-head">
                    <span>Popover size</span>
                  </div>
                  <div class="vi-seg" role="group" aria-label="Popover size">
                    {#each popoverSizeOptions as opt}
                      <button
                        type="button"
                        aria-pressed={store.popoverSize === opt.value}
                        disabled={store.popoverSizeSaving}
                        onclick={() => void store.setPopoverSize(opt.value)}
                      >
                        {opt.label}
                      </button>
                    {/each}
                  </div>
                  <span class="vi-sub-row">Scales automatically with Interface scale.</span>
                </div>
              </div>

              <div class="vi-monitor-section">
                <div class="vi-monitor-head">
                  <span>Popover monitor</span>
                  <button
                    type="button"
                    class="vi-mini-btn"
                    disabled={store.monitorsLoading}
                    onclick={() => void store.refreshMonitors()}
                  >
                    {store.monitorsLoading ? 'Refreshing…' : 'Refresh'}
                  </button>
                </div>
                <div class="vi-monitor-list" role="group" aria-label="Popover monitor">
                  <button
                    type="button"
                    class="vi-monitor-pill"
                    aria-pressed={store.popoverMonitor === null}
                    disabled={store.monitorsSaving}
                    onclick={() => void store.setPopoverMonitor(null)}
                  >
                    <span>Auto (Primary)</span>
                  </button>
                  {#each store.monitors as m (m.name)}
                    {@const posLabel = monitorPositionLabels.get(m.name)}
                    <button
                      type="button"
                      class="vi-monitor-pill"
                      aria-pressed={store.popoverMonitor === m.name}
                      disabled={store.monitorsSaving}
                      title={formatMonitorTooltip(m, posLabel)}
                      onclick={() => void store.setPopoverMonitor(m.name)}
                    >
                      <span>
                        {m.name}{#if m.is_primary}{' '}<span class="vi-monitor-star" aria-label="Primary monitor">★</span>{/if}
                      </span>
                      <span class="vi-monitor-meta">
                        {#if posLabel}{posLabel} · {/if}{m.width}×{m.height}
                      </span>
                    </button>
                  {/each}
                </div>
                <span class="vi-sub-row">
                  Anchors Tray popover bottom-right on the chosen monitor (updates KDE KWin automatically).
                </span>
              </div>
            </div>

            <div class="vi-setting-card vi-setting-card-wide">
              <div class="vi-setting-label">
                <strong>Speech caption balloon</strong>
                <span>Show a floating caption at the bottom-right while agents speak in tray mode.</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Speech caption balloon">
                <button
                  type="button"
                  aria-pressed={store.settings.speechCaptionBalloon}
                  onclick={() => store.updateSettings({ speechCaptionBalloon: true })}
                >
                  On
                </button>
                <button
                  type="button"
                  aria-pressed={!store.settings.speechCaptionBalloon}
                  onclick={() => store.updateSettings({ speechCaptionBalloon: false })}
                >
                  Off
                </button>
              </div>
            </div>

            <div class="vi-setting-card vi-setting-card-wide">
              <div class="vi-setting-label">
                <strong>Remote window control</strong>
                <span>Allow agents to list, focus, minimize, close, or launch desktop windows.</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Remote window control">
                <button
                  type="button"
                  aria-pressed={store.remoteWindowControl}
                  disabled={store.remoteWindowControlSaving}
                  onclick={() => void store.setRemoteWindowControl(true)}
                >
                  On
                </button>
                <button
                  type="button"
                  aria-pressed={!store.remoteWindowControl}
                  disabled={store.remoteWindowControlSaving}
                  onclick={() => void store.setRemoteWindowControl(false)}
                >
                  Off
                </button>
              </div>
            </div>
          {/if}
        </div>

      <!-- ================================================================
           2. MIC & CAPTURE
           ================================================================ -->
      {:else if activeTab === 'capture'}
        <div class="vi-settings-grid">
          {#if showAndroidLegacyBanner}
            <div class="vi-setting-card vi-setting-card-wide vi-android-fallback-card">
              <div class="vi-android-fallback-row">
                <div class="vi-setting-label">
                  <strong>Android capture controls</strong>
                  <span>Configure the floating PTT bubble, reply popover, and video/media pause in Android settings.</span>
                </div>
                <button
                  type="button"
                  class="vi-mini-btn send"
                  onclick={handleOpenLegacyAndroidSettings}
                >
                  Open Android Device Settings (Bubble, Video Pause, Permissions)
                </button>
              </div>
            </div>
          {/if}

          <div class="vi-setting-card">
            <div class="vi-setting-label">
              <strong>{androidBridgeFull ? 'Always-Listening VAD' : 'Hands-Free listening'}</strong>
              <span>Auto-sends spoken replies after a pause, gates playback echo while an agent speaks, and holds incoming audio until you finish.</span>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Silence auto-send delay</span>
              </div>
              <div class="vi-seg vi-seg-silence" role="group" aria-label="Hands-Free silence auto-send delay">
                {#each handsFreeSilenceOptions as opt}
                  <button
                    type="button"
                    aria-pressed={effectiveSilenceMs === opt.value}
                    onclick={() => handleSetSilenceTimeout(opt.value)}
                  >
                    {opt.label}
                  </button>
                {/each}
              </div>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Mic sensitivity & echo gate</span>
              </div>
              <div class="vi-seg vi-seg-sensitivity" role="group" aria-label="Hands-Free microphone sensitivity">
                {#each handsFreeSensitivityOptions as opt}
                  <button
                    type="button"
                    aria-pressed={effectiveVadSensitivity === opt.value}
                    onclick={() => handleSetVadSensitivity(opt.value)}
                  >
                    {opt.label}
                  </button>
                {/each}
              </div>
              <span class="vi-sub-row">Use Very Low in noisy rooms or near loud mechanical keyboards.</span>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Interrupt playback when speaking</span>
              </div>
              {#if store.nativeAndroidRuntime}
                <div class="vi-seg" role="group" aria-label="Interrupt playback when speaking">
                  {#each androidBargeInOptions as opt}
                    <button
                      type="button"
                      aria-pressed={store.androidBargeInMode === opt.value}
                      onclick={() => store.setAndroidBargeInMode(opt.value)}
                    >
                      {opt.label}
                    </button>
                  {/each}
                </div>
                <span class="vi-sub-row">Pauses agent audio when you speak and resumes when you finish. Headphones only avoids speaker echo.</span>
              {:else}
                <div class="vi-seg" role="group" aria-label="Interrupt playback when speaking">
                  <button
                    type="button"
                    aria-pressed={store.bargeInEnabled}
                    onclick={() => store.setBargeInEnabled(true)}
                  >
                    On
                  </button>
                  <button
                    type="button"
                    aria-pressed={!store.bargeInEnabled}
                    onclick={() => store.setBargeInEnabled(false)}
                  >
                    Off
                  </button>
                </div>
                <span class="vi-sub-row">Pauses agent audio when you start speaking and resumes once you finish.</span>
              {/if}
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Live target preview & quick-pick</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Live target preview & quick-pick">
                <button
                  type="button"
                  aria-pressed={effectiveLiveTargetPreview}
                  onclick={() => handleSetLiveTargetPreview(true)}
                >
                  On
                </button>
                <button
                  type="button"
                  aria-pressed={!effectiveLiveTargetPreview}
                  onclick={() => handleSetLiveTargetPreview(false)}
                >
                  Off
                </button>
              </div>
              <span class="vi-sub-row">Detect target session ~1.5s into speech and show 3 quick-pick session chips while speaking.</span>
            </div>

            {#if store.nativeAndroidRuntime && !androidBridgeFull}
              <div class="vi-speaker-note">
                Native Android background service manages playback and always-on audio when active to prevent duplicate audio.
              </div>
            {/if}
          </div>

          <div class="vi-setting-card">
            <div class="vi-setting-label">
              <strong>Transcript & cleanup</strong>
              <span>Control auto-send preview countdown and filler word removal before sending to agents.</span>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Voice transcript preview</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Voice transcript preview duration">
                {#each previewOptions as opt}
                  <button
                    type="button"
                    aria-pressed={store.settings.previewSecs === opt.value}
                    onclick={() => store.updateSettings({ previewSecs: opt.value })}
                  >
                    {opt.label}
                  </button>
                {/each}
              </div>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Remove filler words</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Remove filler words">
                <button
                  type="button"
                  aria-pressed={store.settings.stripFillers}
                  onclick={() => store.updateSettings({ stripFillers: true })}
                >
                  On
                </button>
                <button
                  type="button"
                  aria-pressed={!store.settings.stripFillers}
                  onclick={() => store.updateSettings({ stripFillers: false })}
                >
                  Off
                </button>
              </div>
              <span class="vi-sub-row">Strips hesitations like uh, um, and erm (keeps Dutch 'er' intact).</span>
            </div>
          </div>

          {#if androidBridgeFull && androidSettings}
            <div class="vi-setting-card vi-setting-card-wide">
              <div class="vi-setting-label">
                <strong>Android floating bubble & media</strong>
                <span>Control system-wide Push-to-Talk overlay and automatic pause when watching video or music.</span>
              </div>

              <div class="vi-three-col-sub">
                <div class="vi-monitor-section">
                  <div class="vi-monitor-head">
                    <span>Floating PTT bubble</span>
                  </div>
                  <div class="vi-seg" role="group" aria-label="Floating PTT bubble">
                    <button
                      type="button"
                      aria-pressed={androidSettings.floatingBubbleEnabled}
                      onclick={() => {
                        if (!androidSettings?.floatingBubbleEnabled) {
                          updateNativeSetting('floatingBubbleEnabled', true, 'Floating PTT bubble enabled.');
                        }
                      }}
                    >
                      On
                    </button>
                    <button
                      type="button"
                      aria-pressed={!androidSettings.floatingBubbleEnabled}
                      onclick={() => {
                        if (androidSettings?.floatingBubbleEnabled) {
                          updateNativeSetting('floatingBubbleEnabled', false, 'Floating PTT bubble turned off.');
                        }
                      }}
                    >
                      Off
                    </button>
                  </div>
                  <span class="vi-sub-row">Tap the floating mic button to talk; drag to reposition.</span>
                </div>

                <div class="vi-monitor-section">
                  <div class="vi-monitor-head">
                    <span>Bubble reply popover</span>
                  </div>
                  <div class="vi-seg" role="group" aria-label="Bubble reply popover">
                    <button
                      type="button"
                      aria-pressed={androidSettings.bubbleReplyPopoverEnabled}
                      onclick={() => {
                        if (!androidSettings?.bubbleReplyPopoverEnabled) {
                          updateNativeSetting('bubbleReplyPopoverEnabled', true, 'Bubble reply popover enabled.');
                        }
                      }}
                    >
                      On
                    </button>
                    <button
                      type="button"
                      aria-pressed={!androidSettings.bubbleReplyPopoverEnabled}
                      onclick={() => {
                        if (androidSettings?.bubbleReplyPopoverEnabled) {
                          updateNativeSetting('bubbleReplyPopoverEnabled', false, 'Bubble reply popover turned off.');
                        }
                      }}
                    >
                      Off
                    </button>
                  </div>
                  <span class="vi-sub-row">Show incoming agent question card right next to the bubble.</span>
                </div>

                <div class="vi-monitor-section">
                  <div class="vi-monitor-head">
                    <span>Pause during video / media</span>
                  </div>
                  <div class="vi-seg" role="group" aria-label="Pause during video or media playback">
                    <button
                      type="button"
                      aria-pressed={androidSettings.pauseDuringMediaPlayback}
                      onclick={() => {
                        if (!androidSettings?.pauseDuringMediaPlayback) {
                          updateNativeSetting('pauseDuringMediaPlayback', true, 'Media pause enabled.');
                        }
                      }}
                    >
                      On
                    </button>
                    <button
                      type="button"
                      aria-pressed={!androidSettings.pauseDuringMediaPlayback}
                      onclick={() => {
                        if (androidSettings?.pauseDuringMediaPlayback) {
                          updateNativeSetting('pauseDuringMediaPlayback', false, 'Media pause turned off.');
                        }
                      }}
                    >
                      Off
                    </button>
                  </div>
                  <span class="vi-sub-row">Holds incoming agent voice messages while YouTube, video, or music plays.</span>
                </div>
              </div>

              <div class="vi-monitor-section" style="margin-top: 12px;">
                <div class="vi-monitor-head">
                  <span>Floating bubble idle opacity</span>
                  <strong>{androidSettings.floatingBubbleOpacity}%</strong>
                </div>
                <input
                  class="vi-range"
                  type="range"
                  min="20"
                  max="100"
                  step="5"
                  aria-label="Floating bubble idle opacity"
                  value={androidSettings.floatingBubbleOpacity}
                  oninput={(e) => {
                    const next = Number((e.currentTarget as HTMLInputElement).value);
                    if (androidSettings) {
                      androidSettings = { ...androidSettings, floatingBubbleOpacity: next };
                    }
                    updateNativeSetting('floatingBubbleOpacity', next);
                  }}
                />
                <span class="vi-sub-row">Controls how transparent the bubble looks when idle; brightens to 100% while recording or dragging.</span>
              </div>
            </div>
          {/if}

          <div class="vi-setting-card vi-setting-card-wide">
            <div class="vi-speaker-head">
              <div class="vi-setting-label">
                <strong>Speaker voice lock ("Only my voice")</strong>
                <span>Verify your voiceprint so nearby voices or TV audio are ignored in Hands-Free mode.</span>
              </div>
              {#if !store.speakerUnavailable && store.speakerStatus}
                <div class="vi-speaker-pills">
                  <span class="vi-status-pill {speakerEnrolled ? 'replied' : 'notify'}">
                    {#if speakerEnrolled}
                      {speakerSampleCount}/{MAX_SPEAKER_SAMPLES} samples
                    {:else}
                      Not enrolled
                    {/if}
                  </span>
                </div>
              {/if}
            </div>

            {#if !store.canCompose}
              <span class="vi-sub-row">Connect to a VoxLoop server to manage speaker voice lock.</span>
            {:else if store.speakerLoading && !store.speakerStatus}
              <span class="vi-sub-row">Checking speaker recognition service…</span>
            {:else if store.speakerUnavailable && !store.speakerStatus}
              <div class="vi-speaker-note">
                <span>Speaker voice lock is unavailable on this server or offline.</span>
                <button
                  type="button"
                  class="vi-mini-btn"
                  disabled={store.speakerLoading}
                  onclick={() => void store.loadSpeakerStatus()}
                >
                  Retry
                </button>
              </div>
            {:else if store.speakerStatus}
              <div class="vi-speaker-meta-row">
                <span class="vi-speaker-model-pill" data-ready={speakerModelReady}>
                  <span class="vi-conn-dot" data-state={speakerModelReady ? 'connected' : 'connecting'}></span>
                  <span>{speakerModelReady ? 'CAM++ model ready' : 'Model initializing…'}</span>
                </span>
                {#if speakerVerifyResult}
                  <span
                    class="vi-speaker-result-pill"
                    data-matched={speakerVerifyResult.verified}
                    role="status"
                    aria-live="polite"
                  >
                    {speakerVerifyResult.verified ? 'Matched' : 'Not matched'} · {speakerVerifyResult.score.toFixed(2)}
                  </span>
                {/if}
              </div>

              <div class="vi-speaker-enroll-box">
                <div class="vi-speaker-prompt">
                  <span class="vi-speaker-prompt-label">Speak naturally while recording:</span>
                  <span class="vi-speaker-prompt-quote">
                    "Hey VoxLoop, run the build and let me know when it's ready."
                  </span>
                </div>

                {#if speakerCaptureMode !== 'idle'}
                  <div class="vi-speaker-capture-bar" role="status" aria-live="polite">
                    <div class="vi-speaker-capture-top">
                      <span class="vi-speaker-capture-label">
                        {speakerCaptureMode === 'enroll' ? 'Recording voice sample…' : 'Testing your voice…'}
                      </span>
                      <span class="vi-speaker-countdown">{speakerCountdownSec}s</span>
                    </div>
                    <div class="vi-speaker-level-track" aria-hidden="true">
                      <div
                        class="vi-speaker-level-fill"
                        style={`width: ${Math.max(8, Math.round(speakerCaptureLevel * 100))}%`}
                      ></div>
                    </div>
                  </div>
                {/if}

                <div class="vi-speaker-actions-row">
                  <div class="vi-speaker-actions">
                    {#if speakerCaptureMode !== 'idle'}
                      <button
                        type="button"
                        class="vi-mini-btn send"
                        disabled={!speakerCanStopEarly}
                        title={speakerCanStopEarly
                          ? speakerCaptureMode === 'enroll'
                            ? 'Stop recording and save this voice sample'
                            : 'Stop recording and run voice verification'
                          : 'Keep speaking for at least 1.5s before stopping early'}
                        onclick={finishSpeakerCaptureEarly}
                      >
                        {speakerCaptureMode === 'enroll' ? 'Stop & Save' : 'Stop & Test'}
                      </button>
                      <button
                        type="button"
                        class="vi-mini-btn"
                        onclick={cancelSpeakerCapture}
                      >
                        Cancel
                      </button>
                    {:else}
                      <button
                        type="button"
                        class="vi-mini-btn send"
                        disabled={speakerBusy || !speakerModelReady}
                        onclick={() => void runSpeakerCapture('enroll')}
                      >
                        {store.speakerSaving ? 'Saving…' : 'Record sample (~6s)'}
                      </button>
                      {#if speakerEnrolled}
                        <button
                          type="button"
                          class="vi-mini-btn"
                          disabled={speakerBusy || !speakerModelReady}
                          onclick={() => void runSpeakerCapture('verify')}
                        >
                          Test my voice (~4s)
                        </button>
                      {/if}
                    {/if}
                  </div>
                  {#if speakerEnrolled && speakerCaptureMode === 'idle'}
                    <button
                      type="button"
                      class="vi-mini-btn vi-speaker-clear-btn"
                      disabled={speakerBusy}
                      onclick={() => void handleClearVoiceprint()}
                    >
                      Clear voiceprint
                    </button>
                  {/if}
                </div>

                <span class="vi-speaker-tip">
                  Tip: record 1–2 samples on each microphone you use (laptop, desktop, tablet, phone) — up to {MAX_SPEAKER_SAMPLES} samples.
                </span>
              </div>

              <div class="vi-three-col-sub">
                <div class="vi-monitor-section">
                  <div class="vi-monitor-head">
                    <span>Enable voice lock</span>
                  </div>
                  <div class="vi-seg" role="group" aria-label="Enable speaker voice lock">
                    <button
                      type="button"
                      aria-pressed={!speakerEnabled}
                      disabled={!speakerEnrolled || speakerBusy}
                      onclick={() => {
                        if (speakerEnabled) {
                          void store.saveSpeakerSettings({ enabled: false });
                        }
                      }}
                    >
                      Off
                    </button>
                    <button
                      type="button"
                      aria-pressed={speakerEnabled}
                      disabled={!speakerEnrolled || speakerBusy}
                      onclick={() => {
                        if (!speakerEnabled) {
                          void store.saveSpeakerSettings({ enabled: true });
                        }
                      }}
                    >
                      On
                    </button>
                  </div>
                </div>

                <div class="vi-monitor-section">
                  <div class="vi-monitor-head">
                    <span>Match strictness</span>
                  </div>
                  <div class="vi-seg vi-speaker-strict-seg" role="group" aria-label="Speaker match strictness">
                    {#each strictnessPresets as preset}
                      <button
                        type="button"
                        aria-pressed={Math.abs(activeStrictnessValue - preset.value) < 0.001}
                        disabled={speakerBusy}
                        onclick={() => void store.saveSpeakerSettings({ threshold: preset.value })}
                      >
                        {preset.label}
                      </button>
                    {/each}
                  </div>
                </div>

                <div class="vi-monitor-section">
                  <div class="vi-monitor-head">
                    <span>Also apply to Hold-to-Talk</span>
                  </div>
                  <div class="vi-seg" role="group" aria-label="Apply voice lock to Hold-to-Talk">
                    <button
                      type="button"
                      aria-pressed={!speakerApplyToPtt}
                      disabled={!speakerEnrolled || speakerBusy}
                      onclick={() => {
                        if (speakerApplyToPtt) {
                          void store.saveSpeakerSettings({ apply_to_ptt: false });
                        }
                      }}
                    >
                      Hands-free only
                    </button>
                    <button
                      type="button"
                      aria-pressed={speakerApplyToPtt}
                      disabled={!speakerEnrolled || speakerBusy}
                      onclick={() => {
                        if (!speakerApplyToPtt) {
                          void store.saveSpeakerSettings({ apply_to_ptt: true });
                        }
                      }}
                    >
                      Hands-free + PTT
                    </button>
                  </div>
                </div>
              </div>
            {/if}

            {#if speakerCaptureError}
              <div class="vi-inline-error" role="alert">{speakerCaptureError}</div>
            {:else if store.speakerError}
              <div class="vi-inline-error" role="alert">{store.speakerError}</div>
            {/if}
          </div>

          {#if store.desktopRuntime}
            <div class="vi-setting-card">
              <div class="vi-setting-label">
                <strong>Global Push-to-Talk hotkey</strong>
                <span>Trigger recording from any window on your desktop.</span>
              </div>

              {#if store.platform === 'linux'}
                <div class="vi-seg" role="group" aria-label="Linux global hotkey backend">
                  <button
                    type="button"
                    aria-pressed={store.settings.linuxHotkeyBackend === 'evdev'}
                    onclick={() => setLinuxBackend('evdev')}
                  >
                    evdev (hold key)
                  </button>
                  <button
                    type="button"
                    aria-pressed={store.settings.linuxHotkeyBackend === 'portal'}
                    onclick={() => setLinuxBackend('portal')}
                  >
                    xdg-desktop-portal
                  </button>
                </div>
              {/if}

              {#if store.platform === 'linux' && store.settings.linuxHotkeyBackend === 'evdev'}
                <div class="vi-seg" role="group" aria-label="Linux evdev Push-to-Talk key">
                  {#each evdevKeys as key}
                    <button
                      type="button"
                      aria-pressed={store.settings.pttKey === key}
                      onclick={() => store.updateSettings({ pttKey: key })}
                    >
                      {key}
                    </button>
                  {/each}
                </div>
              {:else if store.platform === 'windows'}
                <div class="vi-ptt-key-list" role="group" aria-label="Windows Push-to-Talk key">
                  {#each windowsKeys as key}
                    <button
                      type="button"
                      class="vi-ptt-key-pill"
                      aria-pressed={store.settings.pttKey === key}
                      onclick={() => store.updateSettings({ pttKey: key })}
                    >
                      {key}
                    </button>
                  {/each}
                </div>
                <span class="vi-sub-row">
                  Hold any single key (low-level hook, no admin needed) or use Ctrl+Shift+Space.
                </span>
              {:else if store.platform === 'macos'}
                <div class="vi-seg" role="group" aria-label="macOS Push-to-Talk key">
                  {#each macosKeys as key}
                    <button
                      type="button"
                      aria-pressed={store.settings.pttKey === key}
                      onclick={() => store.updateSettings({ pttKey: key })}
                    >
                      {key}
                    </button>
                  {/each}
                </div>
              {:else}
                <div class="vi-kv">
                  <span>Shortcut</span>
                  <code>Ctrl+Shift+Space</code>
                </div>
              {/if}

              {#if store.platform === 'linux' && store.settings.linuxHotkeyBackend === 'portal'}
                <div class="vi-field-row">
                  <button
                    type="button"
                    class="vi-mini-btn send"
                    disabled={store.pttConfiguring}
                    onclick={() => void store.configurePttShortcut()}
                  >
                    {store.pttConfiguring ? 'Opening…' : 'Configure / Bind shortcut'}
                  </button>
                  <button
                    type="button"
                    class="vi-mini-btn"
                    onclick={() => void store.refreshPttStatus()}
                  >
                    Refresh status
                  </button>
                </div>
              {/if}

              {#if store.pttStatus}
                {#if store.pttStatus.error}
                  <div class="vi-inline-error" role="alert">{store.pttStatus.error}</div>
                {:else if store.pttStatus.active_backend}
                  <span class="vi-sub-row">
                    Active ({store.pttStatus.active_backend}){#if store.pttStatus.detail} · {store.pttStatus.detail}{/if}
                  </span>
                {/if}
              {/if}
            </div>

            <div class="vi-setting-card">
              <div class="vi-setting-label">
                <strong>Recording indicator</strong>
                <span>Choose what appears when you press Push-to-Talk while the tray is hidden.</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Push-to-Talk recording indicator">
                {#each recordingIndicatorOptions as opt}
                  <button
                    type="button"
                    aria-pressed={store.settings.recordingIndicator === opt.value}
                    disabled={store.recordingIndicatorSaving}
                    onclick={() => void store.setRecordingIndicator(opt.value)}
                  >
                    {opt.label}
                  </button>
                {/each}
              </div>
            </div>
          {/if}
        </div>

      <!-- ================================================================
           3. DICTIONARY
           ================================================================ -->
      {:else if activeTab === 'dictionary'}
        <div class="vi-settings-grid">
          {#if !store.canCompose}
            <div class="vi-setting-card vi-setting-card-wide">
              <span class="vi-sub-row">Connect to a VoxLoop server to manage the STT dictionary.</span>
            </div>
          {:else if store.dictionaryLoading && !dictConfig}
            <div class="vi-setting-card vi-setting-card-wide">
              <span class="vi-sub-row">Loading custom dictionary…</span>
            </div>
          {:else if store.dictionaryUnavailable && !dictConfig}
            <div class="vi-setting-card vi-setting-card-wide">
              <div class="vi-speaker-note">
                <span>Custom dictionary is unavailable on this server or offline.</span>
                <button
                  type="button"
                  class="vi-mini-btn"
                  disabled={store.dictionaryLoading}
                  onclick={() => void store.loadDictionary()}
                >
                  Retry
                </button>
              </div>
            </div>
          {:else if dictConfig}
            <div class="vi-setting-card">
              <div class="vi-speaker-head">
                <div class="vi-setting-label">
                  <strong>Dictionary engine</strong>
                  <span>Apply exact word-boundary replacements after speech transcription.</span>
                </div>
                <div class="vi-speaker-pills">
                  <span class="vi-status-pill {dictEnabled ? 'replied' : 'notify'}">
                    {#if !dictEnabled}
                      Off
                    {:else}
                      {dictEnabledCustomCount} custom{#if dictUseBuiltin}{' · '}{dictBuiltinCount} dev{/if}
                    {/if}
                  </span>
                </div>
              </div>

              <div class="vi-seg" role="group" aria-label="Custom STT dictionary">
                <button
                  type="button"
                  aria-pressed={!dictEnabled}
                  disabled={dictBusy}
                  onclick={() => {
                    if (dictEnabled) {
                      void store.saveDictionary({ enabled: false }, 'Custom dictionary turned off.');
                    }
                  }}
                >
                  Off
                </button>
                <button
                  type="button"
                  aria-pressed={dictEnabled}
                  disabled={dictBusy}
                  onclick={() => {
                    if (!dictEnabled) {
                      void store.saveDictionary({ enabled: true }, 'Custom dictionary enabled.');
                    }
                  }}
                >
                  On
                </button>
              </div>

              <div class="vi-monitor-section">
                <div class="vi-monitor-head">
                  <span>Built-in dev terms</span>
                  <button
                    type="button"
                    class="vi-mini-btn"
                    aria-expanded={dictBuiltinExpanded}
                    onclick={() => (dictBuiltinExpanded = !dictBuiltinExpanded)}
                  >
                    {dictBuiltinExpanded ? 'Hide terms' : `Inspect (${dictBuiltinCount})`}
                  </button>
                </div>
                <div class="vi-seg" role="group" aria-label="Built-in developer terms">
                  <button
                    type="button"
                    aria-pressed={!dictUseBuiltin}
                    disabled={dictBusy || !dictEnabled}
                    onclick={() => {
                      if (dictUseBuiltin) {
                        void store.saveDictionary(
                          { use_builtin_dev_terms: false },
                          'Built-in dev terms turned off.',
                        );
                      }
                    }}
                  >
                    Off
                  </button>
                  <button
                    type="button"
                    aria-pressed={dictUseBuiltin}
                    disabled={dictBusy || !dictEnabled}
                    onclick={() => {
                      if (!dictUseBuiltin) {
                        void store.saveDictionary(
                          { use_builtin_dev_terms: true },
                          'Built-in dev terms enabled.',
                        );
                      }
                    }}
                  >
                    On
                  </button>
                </div>
              </div>
            </div>

            <div class="vi-setting-card">
              <div class="vi-speaker-head">
                <div class="vi-setting-label">
                  <strong>Live phrase tester</strong>
                  <span>Preview how active custom and built-in rules rewrite a transcript before saving.</span>
                </div>
                {#if dictTestPhrase.trim().length > 0}
                  <div class="vi-speaker-pills">
                    <span class="vi-status-pill {dictTestChanged ? 'replied' : 'notify'}">
                      {dictTestChanged ? 'Matched' : 'Unchanged'}
                    </span>
                  </div>
                {/if}
              </div>

              <input
                type="text"
                class="vi-dict-test-input"
                bind:value={dictTestPhrase}
                placeholder="Try e.g. check anti-gravity on tail scale"
                aria-label="Test dictionary phrase"
              />

              {#if dictTestPhrase.trim().length > 0}
                <div class="vi-dict-preview" role="status" aria-live="polite">
                  <span class="vi-dict-preview-label">Rewritten output</span>
                  <span class="vi-dict-preview-text">{dictTestOutput}</span>
                </div>
              {:else}
                <span class="vi-sub-row">
                  Matches case-insensitively on word boundaries. Custom rules take precedence over built-in terms.
                </span>
              {/if}
            </div>

            {#if dictBuiltinExpanded}
              <div class="vi-setting-card vi-setting-card-wide">
                <div class="vi-monitor-head">
                  <span>Built-in developer terms ({dictBuiltinCount})</span>
                  <button
                    type="button"
                    class="vi-mini-btn"
                    onclick={() => (dictBuiltinExpanded = false)}
                  >
                    Hide
                  </button>
                </div>
                <div class="vi-dict-builtin-panel" aria-label="Built-in developer term replacements">
                  {#each store.dictionaryBuiltinEntries as item (`${item.from}->${item.to}`)}
                    <span class="vi-dict-builtin-chip">
                      <code>{item.from}</code>
                      <span class="vi-dict-arrow" aria-hidden="true">→</span>
                      <strong>{item.to}</strong>
                    </span>
                  {/each}
                </div>
              </div>
            {/if}

            <div class="vi-setting-card vi-setting-card-wide">
              <div class="vi-speaker-head">
                <div class="vi-setting-label">
                  <strong>Custom rules</strong>
                  <span>Add, edit, toggle, or remove your own speech-to-text corrections.</span>
                </div>
                <div class="vi-speaker-pills">
                  <span class="vi-status-pill notify">{dictEntries.length}/{MAX_DICTIONARY_ENTRIES}</span>
                </div>
              </div>

              <form class="vi-dict-add-form" onsubmit={handleAddDictionaryRule}>
                <input
                  type="text"
                  class="vi-dict-input"
                  bind:value={dictFromDraft}
                  maxlength={MAX_DICTIONARY_FROM_CHARS}
                  disabled={dictBusy}
                  placeholder="Heard as… (e.g. main claw)"
                  aria-label="Misheard phrase"
                />
                <input
                  type="text"
                  class="vi-dict-input"
                  bind:value={dictToDraft}
                  maxlength={MAX_DICTIONARY_TO_CHARS}
                  disabled={dictBusy}
                  placeholder="Replace with… (e.g. Main Claude)"
                  aria-label="Replacement text"
                />
                <button
                  type="submit"
                  class="vi-mini-btn send"
                  disabled={dictBusy || !dictFromDraft.trim() || !dictToDraft.trim()}
                >
                  {store.dictionarySaving ? 'Saving…' : 'Add rule'}
                </button>
              </form>

              {#if dictFormError}
                <div class="vi-inline-error" role="alert">{dictFormError}</div>
              {/if}

              {#if dictEntries.length > 0}
                <div class="vi-dict-list" role="list" aria-label="Custom STT dictionary rules">
                  {#each dictEntries as entry, idx (`${entry.from}-${idx}`)}
                    {#if dictEditingIndex === idx}
                      <form class="vi-dict-edit-row" onsubmit={handleSaveEditedDictionaryRule}>
                        <input
                          type="text"
                          class="vi-dict-input"
                          bind:value={dictEditFromDraft}
                          maxlength={MAX_DICTIONARY_FROM_CHARS}
                          disabled={dictBusy}
                          aria-label="Edit misheard phrase"
                        />
                        <input
                          type="text"
                          class="vi-dict-input"
                          bind:value={dictEditToDraft}
                          maxlength={MAX_DICTIONARY_TO_CHARS}
                          disabled={dictBusy}
                          aria-label="Edit replacement text"
                        />
                        <div class="vi-dict-row-actions">
                          <button
                            type="submit"
                            class="vi-mini-btn send"
                            disabled={dictBusy || !dictEditFromDraft.trim() || !dictEditToDraft.trim()}
                          >
                            Save
                          </button>
                          <button
                            type="button"
                            class="vi-mini-btn"
                            disabled={dictBusy}
                            onclick={cancelEditDictionaryRule}
                          >
                            Cancel
                          </button>
                        </div>
                      </form>
                    {:else}
                      <div class="vi-dict-row" role="listitem" data-disabled={!entry.enabled || !dictEnabled}>
                        <div class="vi-dict-pair">
                          <code>{entry.from}</code>
                          <span class="vi-dict-arrow" aria-hidden="true">→</span>
                          <strong>{entry.to}</strong>
                        </div>
                        <div class="vi-dict-row-actions">
                          <button
                            type="button"
                            class="vi-dict-toggle-pill"
                            aria-pressed={entry.enabled}
                            disabled={dictBusy}
                            title={entry.enabled ? 'Disable rule' : 'Enable rule'}
                            onclick={() => void handleToggleDictionaryRule(idx)}
                          >
                            {entry.enabled ? 'On' : 'Off'}
                          </button>
                          <button
                            type="button"
                            class="vi-dict-edit-btn"
                            disabled={dictBusy}
                            aria-label={`Edit rule ${entry.from}`}
                            title={`Edit rule "${entry.from}"`}
                            onclick={() => beginEditDictionaryRule(idx)}
                          >
                            Edit
                          </button>
                          <button
                            type="button"
                            class="vi-dict-remove-btn"
                            disabled={dictBusy}
                            aria-label={`Remove rule ${entry.from}`}
                            title={`Remove rule "${entry.from}"`}
                            onclick={() => void handleRemoveDictionaryRule(idx)}
                          >
                            ×
                          </button>
                        </div>
                      </div>
                    {/if}
                  {/each}
                </div>
              {:else}
                <div class="vi-dict-empty">
                  No custom rules yet. Add phrases speech-to-text often mishears above.
                </div>
              {/if}

              {#if store.dictionaryError}
                <div class="vi-inline-error" role="alert">{store.dictionaryError}</div>
              {/if}
            </div>
          {/if}
        </div>

      <!-- ================================================================
           4. VOICES & ROUTING
           ================================================================ -->
      {:else if activeTab === 'voices'}
        <div class="vi-settings-grid">
          <div class="vi-setting-card">
            <div class="vi-speaker-head">
              <div class="vi-setting-label">
                <strong>Preferred voice provider</strong>
                <span>Choose which provider agents use when picking or auto-assigning voices. Manual per-session voice pins still apply.</span>
              </div>
              {#if activeProviderPrefPill}
                <div class="vi-speaker-pills">
                  <span class="vi-status-pill replied">{activeProviderPrefPill}</span>
                </div>
              {/if}
            </div>

            <div
              class="vi-seg vi-provider-pref-seg"
              role="group"
              aria-label="Preferred voice provider"
            >
              {#each VOICE_PROVIDER_OPTIONS as opt (opt.value)}
                <button
                  type="button"
                  aria-pressed={store.preferredVoiceProvider === opt.value}
                  disabled={!store.canCompose || store.voicesSaving || store.voiceModelSwitching}
                  title={opt.hint}
                  onclick={() => selectPreferredVoiceProvider(opt.value)}
                >
                  {opt.label}
                </button>
              {/each}
            </div>

            {#if activeProviderPrefNote}
              <span class="vi-sub-row" role="status" aria-live="polite">{activeProviderPrefNote}</span>
            {/if}

            <div class="vi-kv-list vi-voice-quick-summary">
              <div class="vi-kv">
                <span>Default agent voice</span>
                <code>{mainVoiceLabel}</code>
              </div>
              <div class="vi-kv">
                <span>Intro announcement voice</span>
                <code>{introVoiceLabel}</code>
              </div>
            </div>
          </div>

          <div class="vi-setting-card">
            <div class="vi-setting-label">
              <strong>Default dispatch & agent names</strong>
              <span>Where unaddressed spoken messages go, plus friendly names for sharper voice routing.</span>
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Default catch-all session</span>
                <button
                  type="button"
                  class="vi-mini-btn"
                  onclick={openSessionsView}
                >
                  Sessions ({store.sessions.length})
                </button>
              </div>
              <form class="vi-field-row" onsubmit={saveDefaultTarget}>
                <input
                  type="text"
                  bind:value={defaultTargetDraft}
                  disabled={!store.canCompose || store.defaultDispatchSaving}
                  placeholder="e.g. Main Antigravity"
                  aria-label="Default catch-all session"
                />
                <button
                  type="submit"
                  class="vi-mini-btn send"
                  disabled={!store.canCompose || store.defaultDispatchSaving}
                >
                  {store.defaultDispatchSaving ? 'Saving…' : 'Save'}
                </button>
                {#if store.defaultDispatchTarget}
                  <button
                    type="button"
                    class="vi-mini-btn"
                    disabled={!store.canCompose || store.defaultDispatchSaving}
                    onclick={clearDefaultTarget}
                  >
                    Clear
                  </button>
                {/if}
              </form>
              {#if defaultTargetQuickPicks.length > 0}
                <div class="vi-quick-picks" role="group" aria-label="Active session quick picks">
                  {#each defaultTargetQuickPicks as label (label)}
                    {@const isSelected =
                      store.defaultDispatchTarget !== null &&
                      store.defaultDispatchTarget.trim().toLowerCase() === label.toLowerCase()}
                    <button
                      type="button"
                      class="vi-quick-pick-pill"
                      aria-pressed={isSelected}
                      disabled={!store.canCompose || store.defaultDispatchSaving}
                      title={`Set default catch-all session to ${label}`}
                      onclick={() => pickDefaultTarget(label)}
                    >
                      {label}
                    </button>
                  {/each}
                </div>
              {/if}
            </div>

            <div class="vi-monitor-section">
              <div class="vi-monitor-head">
                <span>Friendly agent names</span>
              </div>
              <div class="vi-seg" role="group" aria-label="Friendly agent names">
                <button
                  type="button"
                  aria-pressed={!store.friendlyNamesEnabled}
                  disabled={!store.canCompose || store.friendlyNamesSaving}
                  onclick={() => {
                    if (store.friendlyNamesEnabled) {
                      void store.setFriendlyNamesEnabled(false);
                    }
                  }}
                >
                  Off
                </button>
                <button
                  type="button"
                  aria-pressed={store.friendlyNamesEnabled}
                  disabled={!store.canCompose || store.friendlyNamesSaving}
                  onclick={() => {
                    if (!store.friendlyNamesEnabled) {
                      void store.setFriendlyNamesEnabled(true);
                    }
                  }}
                >
                  On
                </button>
              </div>
              <span class="vi-sub-row">Assign short names (Alex, Maya, Liam) to sessions for spoken intros.</span>
            </div>
          </div>

          <VoiceControlPanel {store} onOpenServerTab={() => selectTab('server')} />
        </div>

      <!-- ================================================================
           5. SERVER & DEVICES
           ================================================================ -->
      {:else}
        <div class="vi-settings-grid">
          {#if showAndroidLegacyBanner}
            <div class="vi-setting-card vi-setting-card-wide vi-android-fallback-card">
              <div class="vi-android-fallback-row">
                <div class="vi-setting-label">
                  <strong>Android permissions & native settings</strong>
                  <span>Grant microphone, notification, battery, and overlay permissions in the Android screen.</span>
                </div>
                <button
                  type="button"
                  class="vi-mini-btn send"
                  onclick={handleOpenLegacyAndroidSettings}
                >
                  Open Android Device Settings (Bubble, Video Pause, Permissions)
                </button>
              </div>
            </div>
          {/if}

          <div class="vi-setting-card vi-setting-card-wide">
            <div class="vi-speaker-head">
              <div class="vi-setting-label">
                <strong>Server & engine health</strong>
                <span>Live speech recognition, voice verification, and synthesis backends.</span>
              </div>
              <div class="vi-speaker-pills">
                <span
                  class="vi-status-pill {store.connectionState === 'connected'
                    ? 'replied'
                    : store.connectionState === 'offline'
                      ? 'dismissed'
                      : 'ask'}"
                >
                  {store.connectionState === 'connected'
                    ? 'Connected'
                    : store.connectionState === 'reconnecting'
                      ? 'Reconnecting'
                      : store.connectionState === 'connecting'
                        ? 'Connecting'
                        : 'Offline'}
                </span>
              </div>
            </div>

            <div class="vi-engine-grid" role="list" aria-label="Speech engine health">
              {#each engineHealthTiles as engine (engine.id)}
                <div class="vi-engine-tile" role="listitem">
                  <div class="vi-engine-tile-top">
                    <span class="vi-engine-name" title={engine.name}>{engine.name}</span>
                    <span class="vi-engine-status" data-state={engine.state}>
                      <span class="vi-engine-dot" aria-hidden="true"></span>
                      <span>{engine.statusText}</span>
                    </span>
                  </div>
                  <span class="vi-engine-role">{engine.role}</span>
                  <code class="vi-engine-detail" title={engine.detail}>{engine.detail}</code>
                </div>
              {/each}
            </div>

            <div class="vi-kv-grid">
              <div class="vi-kv">
                <span>This device</span>
                <code>{store.deviceId}</code>
              </div>
              {#if store.serverConfig}
                <div class="vi-kv">
                  <span>Server version</span>
                  <code>{store.serverConfig.version}</code>
                </div>
                <div class="vi-kv">
                  <span>TTS provider</span>
                  <code>{store.serverConfig.tts_provider}</code>
                </div>
                <div class="vi-kv">
                  <span>Voices loaded</span>
                  <code>{voiceCountTotal}</code>
                </div>
              {/if}
            </div>

            {#if store.configError}
              <div class="vi-inline-error" role="alert">{store.configError}</div>
            {/if}
          </div>

          <div class="vi-setting-card {store.desktopRuntime || store.nativeAndroidRuntime ? 'vi-setting-card-wide' : ''}">
            <div class="vi-setting-label">
              <strong>Server URL</strong>
              <span>Leave blank for same-origin PWA, or set a remote HTTPS server for desktop.</span>
            </div>
            <form class="vi-field-row" onsubmit={saveServerUrl}>
              <input
                type="text"
                inputmode="url"
                bind:value={serverUrlDraft}
                placeholder={store.desktopRuntime ? 'https://voice.example.ts.net:8452' : 'Same origin (default)'}
                aria-label="VoxLoop server URL"
              />
              <button type="submit" class="vi-mini-btn send">Apply</button>
              {#if store.settings.serverUrl}
                <button
                  type="button"
                  class="vi-mini-btn"
                  onclick={() => {
                    serverUrlDraft = '';
                    store.updateSettings({ serverUrl: '' });
                  }}
                >
                  Reset
                </button>
              {/if}
            </form>
          </div>

          {#if !store.desktopRuntime && !store.nativeAndroidRuntime}
            <div class="vi-setting-card">
              <div class="vi-setting-label">
                <strong>Web Push notifications</strong>
                <span>Receive lock-screen agent alerts when the browser tab is closed.</span>
              </div>

              {#if store.pushSupported}
                <div class="vi-field-row">
                  <button
                    type="button"
                    class="vi-mini-btn {store.pushSubscribed ? '' : 'send'}"
                    disabled={store.pushBusy || (!store.pushSubscribed && !store.serverConfig?.vapid_public_key)}
                    onclick={() => void store.toggleWebPush()}
                  >
                    {#if store.pushBusy}
                      Updating…
                    {:else if store.pushSubscribed}
                      Disable Web Push
                    {:else}
                      Enable Web Push
                    {/if}
                  </button>
                </div>
                {#if !store.serverConfig?.vapid_public_key && !store.pushSubscribed}
                  <span class="vi-sub-row">Server VAPID key not configured yet.</span>
                {/if}
              {:else}
                <span class="vi-sub-row">Web Push requires HTTPS and a supported mobile or desktop browser.</span>
              {/if}

              {#if store.pushError}
                <div class="vi-inline-error" role="alert">{store.pushError}</div>
              {/if}
            </div>
          {/if}

          {#if androidBridgeFull && androidPermissionRows.length > 0}
            <div class="vi-setting-card vi-setting-card-wide">
              <div class="vi-speaker-head">
                <div class="vi-setting-label">
                  <strong>Android permissions</strong>
                  <span>Permissions required for reliable hands-free capture, background alerts, and the floating PTT bubble.</span>
                </div>
                <div class="vi-speaker-pills">
                  <span class="vi-status-pill {missingAndroidPermCount === 0 ? 'replied' : 'ask'}">
                    {missingAndroidPermCount === 0
                      ? 'All granted'
                      : `${missingAndroidPermCount} needed`}
                  </span>
                </div>
              </div>

              <div class="vi-perm-grid" role="list" aria-label="Android device permissions">
                {#each androidPermissionRows as perm (perm.kind)}
                  <div class="vi-perm-card" role="listitem">
                    <div class="vi-perm-copy">
                      <div class="vi-perm-title-row">
                        <strong>{perm.label}</strong>
                        <span
                          class="vi-status-pill {perm.granted
                            ? 'replied'
                            : perm.optional
                              ? 'notify'
                              : 'ask'}"
                        >
                          {perm.granted ? 'Granted' : perm.optional ? 'Optional' : 'Required'}
                        </span>
                      </div>
                      <span>{perm.desc}</span>
                    </div>
                    {#if !perm.granted || perm.kind === 'screenCapture'}
                      <button
                        type="button"
                        class="vi-mini-btn {perm.granted ? '' : 'send'}"
                        onclick={() => handleRequestAndroidPermission(perm.kind)}
                      >
                        {perm.granted ? 'Change' : perm.optional ? 'Enable' : 'Grant'}
                      </button>
                    {/if}
                  </div>
                {/each}
              </div>
            </div>
          {/if}

          <div class="vi-setting-card vi-setting-card-wide">
            <div class="vi-speaker-head">
              <div class="vi-setting-label">
                <strong>Connected devices</strong>
                <span>Only the active speaker auto-plays incoming clips.</span>
              </div>
              <div class="vi-speaker-pills">
                <span class="vi-status-pill notify">{store.connectedDevices.length}</span>
              </div>
            </div>
            {#if store.connectedDevices.length > 0}
              <div class="vi-device-list">
                {#each store.connectedDevices as dev (dev.device_id)}
                  {@const versionLabel = formatDeviceVersion(dev)}
                  <div class="vi-device-row">
                    <div class="vi-device-main">
                      <span class="vi-conn-dot" data-state="connected" aria-hidden="true"></span>
                      <div class="vi-device-meta">
                        <strong>
                          {dev.label}{#if dev.device_id === store.deviceId}{' '}(this device){/if}
                        </strong>
                        <span>
                          {dev.platform} · {dev.device_id}{#if versionLabel}{' · '}{versionLabel}{/if}
                        </span>
                      </div>
                    </div>
                    <div class="vi-device-actions">
                      {#if dev.platform === 'tv'}
                        <button
                          type="button"
                          class="vi-mini-btn"
                          disabled={!store.canCompose}
                          onclick={() => store.openTvRemote(dev.device_id)}
                        >
                          Remote
                        </button>
                      {/if}
                      {#if dev.device_id === store.activeSpeakerDeviceId}
                        <span class="vi-status-pill ask">Speaking</span>
                      {:else}
                        {#if dev.dnd_enabled}
                          <span class="vi-status-pill notify">DND</span>
                        {/if}
                        <button
                          type="button"
                          class="vi-mini-btn"
                          disabled={!store.canCompose}
                          onclick={() => void store.setActiveSpeakerDevice(dev)}
                        >
                          Make active
                        </button>
                      {/if}
                    </div>
                  </div>
                {/each}
              </div>
            {:else}
              <span class="vi-sub-row">No devices currently connected.</span>
            {/if}
          </div>
        </div>
      {/if}
    </div>
  </div>
</section>

<style>
  .vi-zoom-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }

  .vi-zoom-stepper {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 3px;
    border-radius: 9px;
    background: var(--vi-surface);
    border: 1px solid var(--vi-border);
  }

  .vi-zoom-btn {
    appearance: none;
    width: 28px;
    height: 26px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--vi-ink);
    font-size: 14px;
    font-weight: 600;
    line-height: 1;
    display: grid;
    place-items: center;
    cursor: pointer;
    transition: background-color 140ms ease, color 140ms ease;
  }

  .vi-zoom-btn:hover:not(:disabled) {
    background: var(--vi-well-hover);
  }

  .vi-zoom-btn:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .vi-zoom-value {
    font-family: var(--vi-mono);
    font-size: 12px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    color: var(--vi-ink);
    min-width: 44px;
    text-align: center;
  }

  .vi-seg-sensitivity {
    width: 100%;
    flex-wrap: nowrap;
  }

  .vi-seg-sensitivity button {
    flex: 1 1 auto;
    min-width: 0;
    padding: 5px 6px;
    font-size: 11.5px;
    white-space: nowrap;
  }

  @media (max-width: 360px) {
    .vi-seg-sensitivity button {
      padding: 5px 4px;
    }
  }

  .vi-ptt-key-list {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
  }

  .vi-ptt-key-pill {
    appearance: none;
    border: 1px solid var(--vi-border-strong);
    background: var(--vi-surface);
    color: var(--vi-muted);
    font-size: 11.5px;
    font-weight: 560;
    padding: 5px 10px;
    border-radius: 7px;
    cursor: pointer;
    white-space: nowrap;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-ptt-key-pill:hover:not([aria-pressed='true']) {
    background: var(--vi-well-hover);
    color: var(--vi-ink);
  }

  .vi-ptt-key-pill[aria-pressed='true'] {
    background: var(--vi-accent);
    color: var(--vi-accent-ink);
    border-color: var(--vi-accent);
  }
</style>
