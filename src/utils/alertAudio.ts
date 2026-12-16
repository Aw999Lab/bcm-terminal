import type { AlertEvent } from '../bridge/types';

export type AlertSoundMode =
  | 'chime_and_voice'
  | 'chime_only'
  | 'urgent_alarm'
  | 'voice_only';

export function normalizeAlertSoundMode(raw?: string | null): AlertSoundMode {
  switch (raw) {
    case 'chime_only':
    case 'urgent_alarm':
    case 'voice_only':
    case 'chime_and_voice':
      return raw;
    default:
      return 'chime_and_voice';
  }
}

const SYMBOL_ZH_NAMES: Record<string, string> = {
  BTCUSDT: '比特币',
  ETHUSDT: '以太坊',
  SOLUSDT: '索拉纳',
  BNBUSDT: '币安币',
  DOGEUSDT: '狗狗币',
  XRPUSDT: '瑞波币',
  ZECUSDT: '大零币',
  SUIUSDT: 'SUI',
  AVAXUSDT: '雪崩',
  ADAUSDT: '艾达币',
};

function humanizeCoinSymbols(text: string): string {
  let out = text;
  for (const [sym, zh] of Object.entries(SYMBOL_ZH_NAMES)) {
    out = out.replace(new RegExp(`\\b${sym}\\b`, 'gi'), zh);
  }
  return out.replace(/\b([A-Z0-9]{2,10})USDT\b/g, '$1');
}

export function formatAlertSpokenText(
  ev: Pick<AlertEvent, 'title' | 'summary' | 'symbol'>,
): string {
  const cleanTitle = humanizeCoinSymbols(ev.title)
    .replace(/\[[^\]]+\]/g, ' ')
    .replace(/https?:\/\/\S+/gi, '')
    .replace(/[*_`#>|]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();

  const cleanSummary = humanizeCoinSymbols(ev.summary)
    .replace(/https?:\/\/\S+/gi, '')
    .replace(/[*_`#>|]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();

  const combined =
    cleanSummary && cleanSummary !== cleanTitle
      ? `${cleanTitle}，${cleanSummary}`
      : cleanTitle || '币安监控提醒';

  if (combined.length <= 55) {
    return combined;
  }
  return `${combined.slice(0, 54)}。`;
}

export function pickBestZhVoice(
  voices: SpeechSynthesisVoice[],
): SpeechSynthesisVoice | null {
  if (!voices.length) return null;

  const scoreVoice = (v: SpeechSynthesisVoice): number => {
    const lang = (v.lang || '').toLowerCase();
    const name = v.name || '';
    const isZh = lang.startsWith('zh') || /chinese|中文|普通话/i.test(name);
    if (!isZh) return -1000;

    let score = 0;
    if (lang === 'zh-cn' || lang === 'zh_cn') score += 40;
    if (/(xiaoxiao|xiaoyi|yunxi|yunjian|yunyang)/i.test(name)) score += 120;
    if (/(natural|online)/i.test(name)) score += 90;
    if (/(tingting|meijia|google\s*普通话)/i.test(name)) score += 60;
    // Deprioritize legacy robotic Windows SAPI5 voices when natural voices exist
    if (/(huihui|kangkang|yaoyao)/i.test(name)) score -= 80;
    if (!v.localService) score += 15;
    return score;
  };

  let best: SpeechSynthesisVoice | null = null;
  let bestScore = -999;
  for (const v of voices) {
    const s = scoreVoice(v);
    if (s > bestScore) {
      bestScore = s;
      best = v;
    }
  }
  return bestScore > -1000 ? best : null;
}

const CHIME_COALESCE_MS = 450;
const SPEECH_AFTER_CANCEL_DELAY_MS = 60;

let activeAudioCtx: AudioContext | null = null;
let activeAudioCtor: typeof AudioContext | null = null;
let lastChimeAtMs = 0;
let pendingSpeechTimer: ReturnType<typeof setTimeout> | null = null;
let cachedVoices: SpeechSynthesisVoice[] = [];
let voicesListenerAttached = false;
let playbackEpoch = 0;

interface ActiveChimeNode {
  osc: OscillatorNode;
  gain: GainNode;
  ctx: AudioContext;
}

const activeChimeNodes = new Set<ActiveChimeNode>();

function getAudioContextCtor(): typeof AudioContext | undefined {
  if (typeof window === 'undefined') return undefined;
  return (
    window.AudioContext ||
    (window as unknown as { webkitAudioContext?: typeof AudioContext })
      .webkitAudioContext
  );
}

function getAudioContext(): AudioContext | null {
  const Ctor = getAudioContextCtor();
  if (!Ctor) return null;
  try {
    if (!activeAudioCtx || activeAudioCtx.state === 'closed' || activeAudioCtor !== Ctor) {
      activeAudioCtx = new Ctor();
      activeAudioCtor = Ctor;
    }
    if (activeAudioCtx.state === 'suspended') {
      void activeAudioCtx.resume()?.catch(() => {
        // Ignore autoplay rejection when background IPC fires before user gesture
      });
    }
    return activeAudioCtx;
  } catch {
    return null;
  }
}

export function isSpeechSynthesisSupported(): boolean {
  return (
    typeof window !== 'undefined' &&
    'speechSynthesis' in window &&
    Boolean(window.speechSynthesis) &&
    typeof window.speechSynthesis.speak === 'function' &&
    typeof SpeechSynthesisUtterance !== 'undefined'
  );
}

function refreshCachedVoices(): SpeechSynthesisVoice[] {
  if (!isSpeechSynthesisSupported()) return [];
  try {
    const list =
      typeof window.speechSynthesis.getVoices === 'function'
        ? window.speechSynthesis.getVoices()
        : [];
    if (Array.isArray(list) && list.length > 0) {
      cachedVoices = list;
    }
    return list.length > 0 ? list : cachedVoices;
  } catch {
    return cachedVoices;
  }
}

function ensureSpeechVoicesListener(): void {
  if (voicesListenerAttached || !isSpeechSynthesisSupported()) return;
  const synth = window.speechSynthesis;
  const onVoicesChanged = () => {
    refreshCachedVoices();
  };
  try {
    if (typeof synth.addEventListener === 'function') {
      synth.addEventListener('voiceschanged', onVoicesChanged);
      voicesListenerAttached = true;
    } else if ('onvoiceschanged' in synth) {
      synth.onvoiceschanged = onVoicesChanged;
      voicesListenerAttached = true;
    }
  } catch {
    // Ignore restricted speechSynthesis implementations
  }
}

function unlockAudioContextFromGesture(): boolean {
  const ctx = getAudioContext();
  if (!ctx) return false;
  try {
    if (ctx.state === 'suspended') {
      void ctx.resume().catch(() => {
        // Ignore autoplay rejection until a stronger user gesture occurs
      });
    }
    if (
      typeof ctx.createBuffer === 'function' &&
      typeof ctx.createBufferSource === 'function'
    ) {
      const buf = ctx.createBuffer(1, 1, 22050);
      const src = ctx.createBufferSource();
      src.buffer = buf;
      src.connect(ctx.destination);
      src.start(0);
    }
    return ctx.state === 'running';
  } catch {
    return false;
  }
}

let unlockListenersRefCount = 0;
let activeUnlockCleanup: (() => void) | null = null;

/**
 * Installs lightweight document-level user gesture listeners so Web Audio
 * contexts created/resumed during interaction stay unlocked for background IPC alerts.
 */
export function installAudioUnlockListeners(): () => void {
  if (typeof document === 'undefined' || typeof window === 'undefined') {
    return () => {};
  }
  ensureSpeechVoicesListener();
  unlockListenersRefCount += 1;

  if (!activeUnlockCleanup) {
    const events: Array<keyof DocumentEventMap> = ['pointerdown', 'keydown', 'touchstart'];
    let detached = false;
    const detach = () => {
      if (detached) return;
      detached = true;
      for (const evt of events) {
        document.removeEventListener(evt, onUserGesture, true);
      }
      activeUnlockCleanup = null;
    };
    const onUserGesture = () => {
      ensureSpeechVoicesListener();
      refreshCachedVoices();
      const unlocked = unlockAudioContextFromGesture();
      if (unlocked) {
        detach();
      }
    };
    for (const evt of events) {
      document.addEventListener(evt, onUserGesture, { capture: true, passive: true });
    }
    activeUnlockCleanup = detach;
  }

  let released = false;
  return () => {
    if (released) return;
    released = true;
    unlockListenersRefCount = Math.max(0, unlockListenersRefCount - 1);
    if (unlockListenersRefCount === 0 && activeUnlockCleanup) {
      activeUnlockCleanup();
    }
  };
}

function stopScheduledChimes(): void {
  for (const entry of Array.from(activeChimeNodes)) {
    activeChimeNodes.delete(entry);
    try {
      const now = entry.ctx.currentTime;
      entry.gain.gain.cancelScheduledValues?.(now);
      entry.gain.gain.setValueAtTime?.(0, now);
      entry.osc.stop(now);
    } catch {
      // Oscillator may have already finished or been stopped
    }
    try {
      entry.osc.disconnect();
    } catch {
      // Ignore disconnect errors on already torn down nodes
    }
    try {
      entry.gain.disconnect();
    } catch {
      // Ignore disconnect errors on already torn down nodes
    }
  }
}

export function __resetAlertAudioForTests(): void {
  stopAlertAudio();
  activeAudioCtx = null;
  activeAudioCtor = null;
  cachedVoices = [];
  voicesListenerAttached = false;
  unlockListenersRefCount = 0;
  if (activeUnlockCleanup) {
    activeUnlockCleanup();
  }
}

export interface PlayAlertAudioOutcome {
  mode: AlertSoundMode;
  tonePlayed: boolean;
  speechAttempted: boolean;
  fallbackToTone: boolean;
  audioUnavailable: boolean;
  audioSuspended?: boolean;
}

function didSpeechEngineDropUtterance(
  synth: SpeechSynthesis,
  voices: SpeechSynthesisVoice[],
): boolean {
  return voices.length === 0 && !synth.speaking && !synth.pending;
}

function scheduleChimeNodes(ctx: AudioContext, urgent: boolean): boolean {
  const nowMs = Date.now();
  if (lastChimeAtMs > 0 && nowMs - lastChimeAtMs < CHIME_COALESCE_MS) return true;

  stopScheduledChimes();

  try {
    const now = ctx.currentTime;
    const notes = urgent
      ? [
          { freq: 880, start: 0, dur: 0.16, peak: 0.22 },
          { freq: 1174.66, start: 0.2, dur: 0.16, peak: 0.24 },
          { freq: 880, start: 0.44, dur: 0.16, peak: 0.22 },
          { freq: 1174.66, start: 0.64, dur: 0.22, peak: 0.26 },
        ]
      : [
          // Soft, pleasant two-note financial chime (C6 -> E6)
          { freq: 1046.5, start: 0, dur: 0.18, peak: 0.14 },
          { freq: 1318.51, start: 0.14, dur: 0.28, peak: 0.16 },
        ];

    for (const n of notes) {
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = urgent ? 'triangle' : 'sine';
      osc.frequency.setValueAtTime(n.freq, now + n.start);

      gain.gain.setValueAtTime(0.0001, now + n.start);
      gain.gain.exponentialRampToValueAtTime(n.peak, now + n.start + 0.015);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + n.start + n.dur);

      osc.connect(gain);
      gain.connect(ctx.destination);

      const entry: ActiveChimeNode = { osc, gain, ctx };
      activeChimeNodes.add(entry);
      osc.onended = () => {
        activeChimeNodes.delete(entry);
        try {
          osc.disconnect();
        } catch {
          // Ignore already disconnected node
        }
        try {
          gain.disconnect();
        } catch {
          // Ignore already disconnected node
        }
      };

      osc.start(now + n.start);
      osc.stop(now + n.start + n.dur + 0.02);
    }
    lastChimeAtMs = nowMs;
    return true;
  } catch {
    // Ignore audio context errors in restricted environments
    return false;
  }
}

export function playFinancialChime(urgent = false): boolean {
  const ctx = getAudioContext();
  if (!ctx) return false;
  if (ctx.state === 'running') {
    return scheduleChimeNodes(ctx, urgent);
  }
  if (ctx.state === 'suspended' && typeof ctx.resume === 'function') {
    const epochAtCall = playbackEpoch;
    try {
      void ctx
        .resume()
        ?.then(() => {
          if (
            playbackEpoch === epochAtCall &&
            activeAudioCtx === ctx &&
            ctx.state === 'running'
          ) {
            scheduleChimeNodes(ctx, urgent);
          }
        })
        .catch(() => {
          // Ignore autoplay rejection when background IPC fires before user gesture
        });
    } catch {
      // Ignore resume invocation errors
    }
  }
  return false;
}

export function stopAlertAudio(): void {
  if (pendingSpeechTimer !== null) {
    clearTimeout(pendingSpeechTimer);
    pendingSpeechTimer = null;
  }
  lastChimeAtMs = 0;
  playbackEpoch += 1;
  stopScheduledChimes();
  if (typeof window !== 'undefined' && 'speechSynthesis' in window) {
    try {
      window.speechSynthesis.cancel();
    } catch {
      // Ignore environments without speech engine
    }
  }
}

export function playAlertAudio(
  ev: Pick<AlertEvent, 'title' | 'summary' | 'symbol'>,
  modeRaw?: string | null,
): PlayAlertAudioOutcome {
  const mode = normalizeAlertSoundMode(modeRaw);
  const shouldPlayTone = mode !== 'voice_only';
  const shouldSpeak = mode !== 'chime_only';
  const currentEpoch = ++playbackEpoch;

  let tonePlayed = false;
  if (shouldPlayTone) {
    tonePlayed = playFinancialChime(mode === 'urgent_alarm');
  }

  if (!shouldSpeak) {
    return {
      mode,
      tonePlayed,
      speechAttempted: false,
      fallbackToTone: false,
      audioUnavailable: !tonePlayed,
      audioSuspended: !tonePlayed && activeAudioCtx?.state === 'suspended',
    };
  }

  let fallbackTriggered = false;
  const triggerVoiceFallbackChime = () => {
    if (fallbackTriggered || mode !== 'voice_only' || playbackEpoch !== currentEpoch) {
      return;
    }
    fallbackTriggered = true;
    tonePlayed = playFinancialChime(false) || tonePlayed;
  };

  if (!isSpeechSynthesisSupported()) {
    triggerVoiceFallbackChime();
    return {
      mode,
      tonePlayed,
      speechAttempted: false,
      fallbackToTone: fallbackTriggered,
      audioUnavailable: !tonePlayed,
      audioSuspended: !tonePlayed && activeAudioCtx?.state === 'suspended',
    };
  }

  ensureSpeechVoicesListener();

  try {
    if (pendingSpeechTimer !== null) {
      clearTimeout(pendingSpeechTimer);
      pendingSpeechTimer = null;
    }
    const synth = window.speechSynthesis;
    const utter = new SpeechSynthesisUtterance(formatAlertSpokenText(ev));
    utter.lang = 'zh-CN';
    utter.rate = 1.0;
    utter.pitch = 1.02;
    const voices = refreshCachedVoices();
    const bestVoice = pickBestZhVoice(voices);
    if (bestVoice) {
      utter.voice = bestVoice;
    }
    if (mode === 'voice_only') {
      utter.onerror = () => {
        triggerVoiceFallbackChime();
      };
    }
    let speechAttempted = true;
    if (synth.speaking || synth.pending) {
      synth.cancel();
      pendingSpeechTimer = setTimeout(() => {
        pendingSpeechTimer = null;
        if (playbackEpoch !== currentEpoch) return;
        try {
          if (!isSpeechSynthesisSupported()) {
            triggerVoiceFallbackChime();
            return;
          }
          const currentSynth = window.speechSynthesis;
          currentSynth.speak(utter);
          const latestVoices = refreshCachedVoices();
          if (didSpeechEngineDropUtterance(currentSynth, latestVoices)) {
            triggerVoiceFallbackChime();
          }
        } catch {
          triggerVoiceFallbackChime();
        }
      }, SPEECH_AFTER_CANCEL_DELAY_MS);
    } else {
      synth.speak(utter);
      if (didSpeechEngineDropUtterance(synth, voices)) {
        speechAttempted = false;
        triggerVoiceFallbackChime();
      }
    }
    return {
      mode,
      tonePlayed,
      speechAttempted,
      fallbackToTone: fallbackTriggered,
      audioUnavailable: !tonePlayed && !speechAttempted,
      audioSuspended: !tonePlayed && activeAudioCtx?.state === 'suspended',
    };
  } catch {
    triggerVoiceFallbackChime();
    return {
      mode,
      tonePlayed,
      speechAttempted: false,
      fallbackToTone: fallbackTriggered,
      audioUnavailable: !tonePlayed,
      audioSuspended: !tonePlayed && activeAudioCtx?.state === 'suspended',
    };
  }
}
