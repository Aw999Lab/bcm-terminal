import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  __resetAlertAudioForTests,
  formatAlertSpokenText,
  installAudioUnlockListeners,
  isSpeechSynthesisSupported,
  normalizeAlertSoundMode,
  pickBestZhVoice,
  playAlertAudio,
  stopAlertAudio,
} from './alertAudio';

describe('alertAudio', () => {
  afterEach(() => {
    __resetAlertAudioForTests();
    vi.restoreAllMocks();
  });

  it('prefers Microsoft Natural Chinese voices over legacy robotic Huihui voice', () => {
    const voices = [
      { name: 'Microsoft Huihui - Chinese (Simplified, PRC)', lang: 'zh-CN', localService: true },
      { name: 'Microsoft Xiaoxiao Online (Natural) - Chinese (Mainland)', lang: 'zh-CN', localService: false },
      { name: 'Microsoft David Desktop - English (United States)', lang: 'en-US', localService: true },
    ] as unknown as SpeechSynthesisVoice[];

    const chosen = pickBestZhVoice(voices);
    expect(chosen?.name).toContain('Xiaoxiao');
  });

  it('formats alert title & summary into natural concise Chinese speech', () => {
    const spoken = formatAlertSpokenText({
      title: '[短线精灵] BTCUSDT 快速拉升',
      summary: '5分钟上涨 +2.4%，现价 49,200 USDT，详见 https://example.com/a',
      symbol: 'BTCUSDT',
    });
    expect(spoken).toContain('比特币');
    expect(spoken).not.toContain('BTCUSDT');
    expect(spoken).not.toContain('https://');
    expect(spoken.length).toBeLessThanOrEqual(55);
  });

  it('uses natural voice with rate=1.0 for chime_and_voice and skips TTS for chime_only', () => {
    const spokenUtterances: SpeechSynthesisUtterance[] = [];
    const mockVoice = {
      name: 'Microsoft Yunxi Online (Natural) - Chinese (Mainland)',
      lang: 'zh-CN',
      localService: false,
    } as unknown as SpeechSynthesisVoice;

    vi.stubGlobal('SpeechSynthesisUtterance', class {
      text: string;
      lang = '';
      rate = 1;
      pitch = 1;
      voice: SpeechSynthesisVoice | null = null;
      constructor(text: string) {
        this.text = text;
      }
    });
    Object.defineProperty(window, 'speechSynthesis', {
      configurable: true,
      value: {
        cancel: vi.fn(),
        getVoices: () => [mockVoice],
        speak: (u: SpeechSynthesisUtterance) => spokenUtterances.push(u),
      },
    });

    expect(normalizeAlertSoundMode('invalid')).toBe('chime_and_voice');

    playAlertAudio(
      { title: 'ETHUSDT 异动', summary: '带单员建仓 100 ETH', symbol: 'ETHUSDT' },
      'chime_and_voice',
    );
    expect(spokenUtterances).toHaveLength(1);
    expect(spokenUtterances[0].rate).toBe(1.0);
    expect(spokenUtterances[0].voice?.name).toContain('Yunxi');
    expect(spokenUtterances[0].text).toContain('以太坊');

    playAlertAudio(
      { title: 'BTCUSDT 预警', summary: '达到目标位', symbol: 'BTCUSDT' },
      'chime_only',
    );
    expect(spokenUtterances).toHaveLength(1);
  });

  it('defers speech after cancel when WebView speechSynthesis is active and coalesces burst chimes', () => {
    vi.useFakeTimers();
    const calls: string[] = [];
    const oscStarts: number[] = [];

    vi.stubGlobal('SpeechSynthesisUtterance', class {
      text: string;
      lang = '';
      rate = 1;
      pitch = 1;
      voice: SpeechSynthesisVoice | null = null;
      onerror: ((ev: unknown) => void) | null = null;
      constructor(text: string) {
        this.text = text;
      }
    });
    vi.stubGlobal('AudioContext', class {
      currentTime = 0;
      state = 'running';
      destination = {};
      resume = vi.fn();
      createOscillator() {
        return {
          type: 'sine',
          frequency: { setValueAtTime: vi.fn() },
          connect: vi.fn(),
          disconnect: vi.fn(),
          start: (t: number) => oscStarts.push(t),
          stop: vi.fn(),
          onended: null as null | (() => void),
        };
      }
      createGain() {
        return {
          gain: { setValueAtTime: vi.fn(), exponentialRampToValueAtTime: vi.fn(), cancelScheduledValues: vi.fn() },
          connect: vi.fn(),
          disconnect: vi.fn(),
        };
      }
    });

    const synth = {
      speaking: true,
      pending: false,
      cancel: () => calls.push('cancel'),
      getVoices: () => [],
      speak: (u: SpeechSynthesisUtterance) => calls.push(`speak:${u.text}`),
    };
    Object.defineProperty(window, 'speechSynthesis', {
      configurable: true,
      value: synth,
    });

    try {
      playAlertAudio({ title: 'BTCUSDT 信号1', summary: '首条消息', symbol: 'BTCUSDT' }, 'chime_and_voice');
      playAlertAudio({ title: 'ETHUSDT 信号2', summary: '最新消息', symbol: 'ETHUSDT' }, 'chime_and_voice');

      // Burst chime must coalesce (only first chime triggers oscillators)
      expect(oscStarts.length).toBe(2);
      // Must NOT synchronously call cancel() + speak() in the same tick while speaking=true
      expect(calls.some((c) => c.startsWith('speak:'))).toBe(false);

      vi.advanceTimersByTime(100);
      expect(calls.filter((c) => c.startsWith('speak:'))).toHaveLength(1);
      expect(calls[calls.length - 1]).toContain('以太坊');

      // stopAlertAudio cancels any pending queued speech before timer fires
      playAlertAudio({ title: 'SOLUSDT 信号3', summary: '待取消', symbol: 'SOLUSDT' }, 'voice_only');
      stopAlertAudio();
      vi.advanceTimersByTime(200);
      expect(calls.filter((c) => c.startsWith('speak:'))).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it('pre-unlocks AudioContext on first user gesture for background async alerts (#505)', () => {
    const resumeMock = vi.fn().mockResolvedValue(undefined);
    let ctxState: AudioContextState = 'suspended';
    const createdContexts: Array<{ state: AudioContextState }> = [];

    class MockAudioContext {
      state: AudioContextState = ctxState;
      currentTime = 0;
      destination = {};
      resume = vi.fn(() => {
        this.state = 'running';
        ctxState = 'running';
        return resumeMock();
      });
      createOscillator = vi.fn(() => ({
        type: 'sine',
        frequency: { setValueAtTime: vi.fn() },
        connect: vi.fn(),
        disconnect: vi.fn(),
        start: vi.fn(),
        stop: vi.fn(),
        onended: null as null | (() => void),
      }));
      createGain = vi.fn(() => ({
        gain: {
          setValueAtTime: vi.fn(),
          exponentialRampToValueAtTime: vi.fn(),
          cancelScheduledValues: vi.fn(),
        },
        connect: vi.fn(),
        disconnect: vi.fn(),
      }));
      constructor() {
        createdContexts.push(this);
      }
    }

    vi.stubGlobal('AudioContext', MockAudioContext);

    const cleanup = installAudioUnlockListeners();
    expect(createdContexts).toHaveLength(0);

    document.dispatchEvent(new Event('pointerdown'));
    expect(createdContexts).toHaveLength(1);
    expect(resumeMock).toHaveBeenCalledTimes(1);
    expect(createdContexts[0].state).toBe('running');

    // Subsequent background alert reuses unlocked AudioContext
    playAlertAudio(
      { title: 'BTCUSDT 突破', summary: '触发预警', symbol: 'BTCUSDT' },
      'chime_only',
    );
    expect(createdContexts).toHaveLength(1);
    cleanup();
  });

  it('stopAlertAudio immediately mutes and stops all scheduled Web Audio oscillators (#505)', () => {
    const oscillators: Array<{ stop: ReturnType<typeof vi.fn>; disconnect: ReturnType<typeof vi.fn> }> = [];
    const gains: Array<{ gain: { cancelScheduledValues: ReturnType<typeof vi.fn>; setValueAtTime: ReturnType<typeof vi.fn> } }> = [];

    class MockAudioContext {
      state: AudioContextState = 'running';
      currentTime = 1.25;
      destination = {};
      resume = vi.fn().mockResolvedValue(undefined);
      createOscillator = vi.fn(() => {
        const osc = {
          type: 'triangle',
          frequency: { setValueAtTime: vi.fn() },
          connect: vi.fn(),
          disconnect: vi.fn(),
          start: vi.fn(),
          stop: vi.fn(),
          onended: null as null | (() => void),
        };
        oscillators.push(osc);
        return osc;
      });
      createGain = vi.fn(() => {
        const g = {
          gain: {
            setValueAtTime: vi.fn(),
            exponentialRampToValueAtTime: vi.fn(),
            cancelScheduledValues: vi.fn(),
          },
          connect: vi.fn(),
          disconnect: vi.fn(),
        };
        gains.push(g);
        return g;
      });
    }

    vi.stubGlobal('AudioContext', MockAudioContext);
    Object.defineProperty(window, 'speechSynthesis', {
      configurable: true,
      value: {
        cancel: vi.fn(),
        getVoices: () => [],
        speak: vi.fn(),
      },
    });

    playAlertAudio(
      { title: 'SOLUSDT 强平预警', summary: '出现剧烈波动', symbol: 'SOLUSDT' },
      'urgent_alarm',
    );
    expect(oscillators).toHaveLength(4);

    stopAlertAudio();
    for (const osc of oscillators) {
      expect(osc.stop).toHaveBeenCalledWith(1.25);
      expect(osc.disconnect).toHaveBeenCalled();
    }
    for (const g of gains) {
      expect(g.gain.cancelScheduledValues).toHaveBeenCalledWith(1.25);
      expect(g.gain.setValueAtTime).toHaveBeenCalledWith(0, 1.25);
    }
  });

  it('falls back to financial chime in voice_only when speechSynthesis is missing, empty, or errors (#505)', () => {
    const oscStarts: number[] = [];
    class MockAudioContext {
      state: AudioContextState = 'running';
      currentTime = 0;
      destination = {};
      resume = vi.fn().mockResolvedValue(undefined);
      createOscillator = vi.fn(() => ({
        type: 'sine',
        frequency: { setValueAtTime: vi.fn() },
        connect: vi.fn(),
        disconnect: vi.fn(),
        start: vi.fn((t: number) => oscStarts.push(t)),
        stop: vi.fn(),
        onended: null as null | (() => void),
      }));
      createGain = vi.fn(() => ({
        gain: {
          setValueAtTime: vi.fn(),
          exponentialRampToValueAtTime: vi.fn(),
          cancelScheduledValues: vi.fn(),
        },
        connect: vi.fn(),
        disconnect: vi.fn(),
      }));
    }
    vi.stubGlobal('AudioContext', MockAudioContext);

    // 1) Missing speechSynthesis (Android WebView)
    const prevDescriptor = Object.getOwnPropertyDescriptor(window, 'speechSynthesis');
    delete (window as { speechSynthesis?: unknown }).speechSynthesis;
    expect(isSpeechSynthesisSupported()).toBe(false);

    playAlertAudio(
      { title: 'BTCUSDT 告警', summary: '触发', symbol: 'BTCUSDT' },
      'voice_only',
    );
    expect(oscStarts.length).toBeGreaterThanOrEqual(2);
    oscStarts.length = 0;
    stopAlertAudio();

    // 2) Empty voices & non-speaking engine (Linux WebKitGTK without speech-dispatcher)
    vi.stubGlobal('SpeechSynthesisUtterance', class {
      text: string;
      lang = '';
      rate = 1;
      pitch = 1;
      voice: SpeechSynthesisVoice | null = null;
      onerror: ((ev: unknown) => void) | null = null;
      constructor(text: string) {
        this.text = text;
      }
    });
    Object.defineProperty(window, 'speechSynthesis', {
      configurable: true,
      value: {
        speaking: false,
        pending: false,
        cancel: vi.fn(),
        getVoices: () => [],
        speak: vi.fn(),
      },
    });
    expect(isSpeechSynthesisSupported()).toBe(true);

    playAlertAudio(
      { title: 'ETHUSDT 告警', summary: '触发', symbol: 'ETHUSDT' },
      'voice_only',
    );
    expect(oscStarts.length).toBeGreaterThanOrEqual(2);
    oscStarts.length = 0;
    stopAlertAudio();

    // 3) Voices cached via voiceschanged, then utter.onerror triggers fallback chime
    const spokenUtters: Array<{ onerror: ((ev: unknown) => void) | null }> = [];
    const voicesChangedHandlers: Array<() => void> = [];
    const cachedVoice = {
      name: 'Microsoft Xiaoxiao Online (Natural) - Chinese (Mainland)',
      lang: 'zh-CN',
      localService: false,
    } as unknown as SpeechSynthesisVoice;
    let availableVoices: SpeechSynthesisVoice[] = [cachedVoice];

    Object.defineProperty(window, 'speechSynthesis', {
      configurable: true,
      value: {
        speaking: true,
        pending: false,
        cancel: vi.fn(),
        getVoices: () => availableVoices,
        addEventListener: (_evt: string, fn: () => void) => {
          voicesChangedHandlers.push(fn);
        },
        removeEventListener: vi.fn(),
        speak: vi.fn((u: { onerror: ((ev: unknown) => void) | null }) => {
          spokenUtters.push(u);
        }),
      },
    });

    vi.useFakeTimers();
    try {
      playAlertAudio(
        { title: 'BNBUSDT 告警', summary: '触发', symbol: 'BNBUSDT' },
        'voice_only',
      );
      expect(oscStarts).toHaveLength(0);
      vi.advanceTimersByTime(70);
      // Simulate voiceschanged caching then async error on utter
      voicesChangedHandlers.forEach((fn) => fn());
      availableVoices = [];
      spokenUtters[spokenUtters.length - 1]?.onerror?.({});
      expect(oscStarts.length).toBeGreaterThanOrEqual(2);

      // 4) If stopAlertAudio() was called before async utter.onerror fires, fallback chime must stay cancelled
      oscStarts.length = 0;
      playAlertAudio(
        { title: 'SOLUSDT 告警', summary: '触发', symbol: 'SOLUSDT' },
        'voice_only',
      );
      vi.advanceTimersByTime(70);
      stopAlertAudio();
      spokenUtters[spokenUtters.length - 1]?.onerror?.({});
      expect(oscStarts).toHaveLength(0);
    } finally {
      vi.useRealTimers();
    }

    if (prevDescriptor) {
      Object.defineProperty(window, 'speechSynthesis', prevDescriptor);
    }
  });

  it('falls back to chime in delayed speech branch when empty-voice WebView drops utterance (#629)', () => {
    vi.useFakeTimers();
    const oscStarts: number[] = [];
    vi.stubGlobal('SpeechSynthesisUtterance', class {
      text: string;
      lang = '';
      rate = 1;
      pitch = 1;
      voice: SpeechSynthesisVoice | null = null;
      onerror: ((ev: unknown) => void) | null = null;
      constructor(text: string) {
        this.text = text;
      }
    });
    vi.stubGlobal('AudioContext', class {
      currentTime = 0;
      state = 'running';
      destination = {};
      resume = vi.fn();
      createOscillator = vi.fn(() => ({
        type: 'sine',
        frequency: { setValueAtTime: vi.fn() },
        connect: vi.fn(),
        disconnect: vi.fn(),
        start: vi.fn((t: number) => oscStarts.push(t)),
        stop: vi.fn(),
        onended: null as null | (() => void),
      }));
      createGain = vi.fn(() => ({
        gain: { setValueAtTime: vi.fn(), exponentialRampToValueAtTime: vi.fn(), cancelScheduledValues: vi.fn() },
        connect: vi.fn(),
        disconnect: vi.fn(),
      }));
    });

    const synth = {
      speaking: true,
      pending: false,
      cancel: () => {
        synth.speaking = false;
      },
      getVoices: () => [],
      speak: vi.fn(),
    };
    const prevDescriptor = Object.getOwnPropertyDescriptor(window, 'speechSynthesis');
    Object.defineProperty(window, 'speechSynthesis', {
      configurable: true,
      value: synth,
    });

    try {
      const outcome = playAlertAudio(
        { title: 'BTCUSDT 信号', summary: '测试延迟兜底', symbol: 'BTCUSDT' },
        'voice_only',
      );
      expect(outcome.speechAttempted).toBe(true);
      expect(oscStarts).toHaveLength(0);

      vi.advanceTimersByTime(100);
      expect(synth.speak).toHaveBeenCalledTimes(1);
      expect(oscStarts.length).toBeGreaterThanOrEqual(2);
    } finally {
      vi.useRealTimers();
      if (prevDescriptor) {
        Object.defineProperty(window, 'speechSynthesis', prevDescriptor);
      }
    }
  });

  it('reports tonePlayed=false and audioUnavailable=true when AudioContext stays suspended (#629)', () => {
    const oscStarts: number[] = [];
    vi.stubGlobal('AudioContext', class {
      currentTime = 0;
      state: AudioContextState = 'suspended';
      destination = {};
      resume = vi.fn().mockRejectedValue(new Error('NotAllowedError'));
      createOscillator = vi.fn(() => ({
        type: 'sine',
        frequency: { setValueAtTime: vi.fn() },
        connect: vi.fn(),
        disconnect: vi.fn(),
        start: vi.fn((t: number) => oscStarts.push(t)),
        stop: vi.fn(),
        onended: null as null | (() => void),
      }));
      createGain = vi.fn(() => ({
        gain: { setValueAtTime: vi.fn(), exponentialRampToValueAtTime: vi.fn(), cancelScheduledValues: vi.fn() },
        connect: vi.fn(),
        disconnect: vi.fn(),
      }));
    });

    const first = playAlertAudio(
      { title: 'ETHUSDT 信号', summary: '未解锁音频测试', symbol: 'ETHUSDT' },
      'chime_only',
    );
    expect(first.tonePlayed).toBe(false);
    expect(first.audioUnavailable).toBe(true);
    expect(oscStarts).toHaveLength(0);

    const second = playAlertAudio(
      { title: 'SOLUSDT 信号', summary: '连续未解锁测试', symbol: 'SOLUSDT' },
      'chime_only',
    );
    expect(second.tonePlayed).toBe(false);
    expect(second.audioUnavailable).toBe(true);
  });

  it('plays chime once async AudioContext.resume() resolves to running (#629)', async () => {
    const oscStarts: number[] = [];
    let resolveResume!: () => void;
    vi.stubGlobal('AudioContext', class {
      currentTime = 0;
      state: AudioContextState = 'suspended';
      destination = {};
      resume = vi.fn(
        () =>
          new Promise<void>((res) => {
            resolveResume = () => {
              this.state = 'running';
              res();
            };
          }),
      );
      createOscillator = vi.fn(() => ({
        type: 'sine',
        frequency: { setValueAtTime: vi.fn() },
        connect: vi.fn(),
        disconnect: vi.fn(),
        start: vi.fn((t: number) => oscStarts.push(t)),
        stop: vi.fn(),
        onended: null as null | (() => void),
      }));
      createGain = vi.fn(() => ({
        gain: { setValueAtTime: vi.fn(), exponentialRampToValueAtTime: vi.fn(), cancelScheduledValues: vi.fn() },
        connect: vi.fn(),
        disconnect: vi.fn(),
      }));
    });

    const outcome = playAlertAudio(
      { title: 'BTCUSDT 信号', summary: '异步解锁测试', symbol: 'BTCUSDT' },
      'chime_only',
    );
    expect(outcome.tonePlayed).toBe(false);
    expect(outcome.audioSuspended).toBe(true);
    expect(oscStarts).toHaveLength(0);

    resolveResume();
    await Promise.resolve();
    await Promise.resolve();
    expect(oscStarts.length).toBeGreaterThanOrEqual(2);
  });
});
