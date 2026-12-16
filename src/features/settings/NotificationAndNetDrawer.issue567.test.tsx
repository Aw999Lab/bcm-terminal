import { useState } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { defaultBridge } from '../../bridge/client';
import type { AppSettings, BcmBridge, SecretStatus } from '../../bridge/types';
import tokensCssRaw from '../../design-system/tokens.css?raw';
import { NotificationAndNetDrawer } from './NotificationAndNetDrawer';

const BASE_SETTINGS: AppSettings = {
  theme: 'Dark',
  proxy_mode: { kind: 'direct_first_auto' },
  phone_cooldown_secs: 300,
  tts_enabled: true,
  popup_enabled: false,
  feishu_enabled: false,
  wechat_pushplus_enabled: false,
  wxpusher_enabled: false,
  voice_phone_provider: 'PushPlusVoice',
  voice_phone_enabled: false,
  personal_readonly_api_enabled: false,
  ntfy_enabled: false,
  alert_sound_mode: 'chime_and_voice',
};

const EMPTY_SECRETS: SecretStatus = {
  has_pushplus_token: false,
  has_feishu_webhook: false,
  has_wxpusher_app_token: false,
  has_wxpusher_uid: false,
  has_miaotixing_id: false,
  has_ntfy_topic_url: false,
  has_coinglass_api_key: false,
  has_binance_readonly_api_key: false,
  has_binance_readonly_api_secret: false,
  has_binance_testnet_api_key: false,
  has_binance_testnet_api_secret: false,
  has_ai_filter_api_key: false,
  pushplus_token_masked: '未配置',
  feishu_webhook_masked: '未配置',
  wxpusher_app_token_masked: '未配置',
  wxpusher_uid_masked: '未配置',
  miaotixing_id_masked: '未配置',
  ntfy_topic_url_masked: '未配置',
  coinglass_api_key_masked: '未配置',
  binance_readonly_api_key_masked: '未配置',
  binance_readonly_api_secret_masked: '未配置',
  binance_testnet_api_key_masked: '未配置',
  binance_testnet_api_secret_masked: '未配置',
  ai_filter_api_key_masked: '未配置',
  secret_storage_backend: '测试加密库',
};

function makeHarnessBridge(initialSecrets: SecretStatus = EMPTY_SECRETS) {
  let currentSecrets: SecretStatus = { ...initialSecrets };
  const testChannel = vi.fn().mockResolvedValue({ ok: true, message: '测试通道调用成功' });
  const saveSecret = vi.fn().mockImplementation(async (key: string, val: string) => {
    const hasVal = val.trim().length > 0;
    if (key === 'miaotixing_id') {
      currentSecrets = {
        ...currentSecrets,
        has_miaotixing_id: hasVal,
        miaotixing_id_masked: hasVal ? 'mt_****99' : '未配置',
      };
    } else if (key === 'pushplus_token') {
      currentSecrets = {
        ...currentSecrets,
        has_pushplus_token: hasVal,
        pushplus_token_masked: hasVal ? 'pp_****88' : '未配置',
      };
    }
  });
  const bridge: BcmBridge = {
    ...defaultBridge,
    saveSecret,
    getSecretStatus: vi.fn().mockImplementation(async () => ({ ...currentSecrets })),
    testChannel,
  };
  return { bridge, saveSecret, testChannel };
}

function DrawerHarness({
  initialSettings = BASE_SETTINGS,
  bridge,
}: {
  initialSettings?: AppSettings;
  bridge: BcmBridge;
}) {
  const [settings, setSettings] = useState<AppSettings>(initialSettings);
  const onSaveSettings = vi.fn().mockImplementation(async (next: AppSettings) => {
    setSettings(next);
  });
  return (
    <NotificationAndNetDrawer
      open={true}
      initialTab="notify"
      onClose={vi.fn()}
      settings={settings}
      settingsReady={true}
      onSaveSettings={onSaveSettings}
      bridge={bridge}
    />
  );
}

describe('Issue #567 NotificationAndNetDrawer UX & voice provider sync', () => {
  it('auto-switches voice_phone_provider to Miaotixing and enables test dial button when saving Miaotixing ID without PushPlus', async () => {
    const user = userEvent.setup();
    const { bridge, testChannel } = makeHarnessBridge();

    render(<DrawerHarness bridge={bridge} />);

    const dialBtn = await screen.findByRole('button', { name: '拨打测试电话' });
    expect(dialBtn).toBeDisabled();

    await user.type(screen.getByLabelText('喵提醒双保险 ID'), 't123456_miao');
    await user.click(screen.getByRole('button', { name: '保存喵提醒密钥' }));

    await waitFor(() => {
      expect(screen.getByLabelText('语音电话运营商通道')).toHaveValue('Miaotixing');
      expect(dialBtn).toBeEnabled();
    });

    await user.click(dialBtn);
    expect(testChannel).toHaveBeenCalledWith('VoicePhoneMiaotixing');
  });

  it('keeps PushPlus provider when already configured and offers one-click switch after saving Miaotixing ID', async () => {
    const user = userEvent.setup();
    const { bridge, testChannel } = makeHarnessBridge({
      ...EMPTY_SECRETS,
      has_pushplus_token: true,
      pushplus_token_masked: 'pp_****11',
    });

    render(<DrawerHarness bridge={bridge} />);

    await user.type(await screen.findByLabelText('喵提醒双保险 ID'), 't_backup_miao');
    await user.click(screen.getByRole('button', { name: '保存喵提醒密钥' }));

    await waitFor(() => {
      expect(screen.getByLabelText('语音电话运营商通道')).toHaveValue('PushPlusVoice');
      expect(screen.getByRole('button', { name: '切换为喵提醒通道' })).toBeInTheDocument();
    });

    await user.click(screen.getByRole('button', { name: '切换为喵提醒通道' }));
    await waitFor(() => {
      expect(screen.getByLabelText('语音电话运营商通道')).toHaveValue('Miaotixing');
    });

    await user.click(screen.getByRole('button', { name: '拨打测试电话' }));
    expect(testChannel).toHaveBeenCalledWith('VoicePhoneMiaotixing');
  });

  it('uses sticky feedback banner, renders visible inline hints for disabled test buttons, and shows audio preview status', async () => {
    const user = userEvent.setup();
    const { bridge } = makeHarnessBridge();

    // Verify CSS sticky class exists in tokens.css
    expect(tokensCssRaw).toMatch(/\.bn-drawer-feedback-sticky\s*\{[^}]*position:\s*sticky;/s);

    render(<DrawerHarness bridge={bridge} />);

    // Feedback banner uses sticky class & dismiss button
    await user.click(await screen.findByRole('button', { name: '保存飞书配置' }));
    const banner = await screen.findByTestId('drawer-feedback-banner');
    expect(banner).toHaveClass('bn-drawer-feedback-sticky');
    await user.click(within(banner).getByRole('button', { name: '关闭提示' }));
    expect(screen.queryByTestId('drawer-feedback-banner')).not.toBeInTheDocument();

    // Visible inline hints for disabled test buttons (not relying solely on title)
    expect(screen.getByText(/请先保存飞书群机器人地址后即可发送测试卡片/)).toBeInTheDocument();
    expect(screen.getByText(/请先保存 WxPusher 应用令牌与个人 UID 后即可发送测试消息/)).toBeInTheDocument();
    expect(screen.getByText(/请先保存 ntfy 私密频道名或地址后即可发送强提醒测试/)).toBeInTheDocument();
    expect(screen.getByText(/请先保存 CoinGlass 开放接口密钥后即可测试连通性/)).toBeInTheDocument();

    // Audio preview visual status when audio output is unavailable (jsdom default)
    await user.click(screen.getByRole('button', { name: '试听声音' }));
    expect(screen.getByTestId('audio-preview-status')).toHaveTextContent('当前设备无法播放音频提示');

    // Audio preview visual status when AudioContext is available
    vi.stubGlobal(
      'AudioContext',
      class {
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
            start: vi.fn(),
            stop: vi.fn(),
            onended: null,
          };
        }
        createGain() {
          return {
            gain: { setValueAtTime: vi.fn(), exponentialRampToValueAtTime: vi.fn(), cancelScheduledValues: vi.fn() },
            connect: vi.fn(),
            disconnect: vi.fn(),
          };
        }
      },
    );
    try {
      await user.click(screen.getByRole('button', { name: '试听声音' }));
      expect(screen.getByTestId('audio-preview-status')).toHaveTextContent(
        '正在试听：清脆叮咚（当前系统暂不支持人声朗读）',
      );

      await user.click(screen.getByRole('button', { name: '停止' }));
      expect(screen.getByTestId('audio-preview-status')).toHaveTextContent('已停止试听');
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('places zero-config local alerts and theme switcher first, removes raw dev jargon, and attaches plain-language HelpTips', async () => {
    const user = userEvent.setup();
    const { bridge } = makeHarnessBridge();

    const prevSpeechDesc = Object.getOwnPropertyDescriptor(window, 'speechSynthesis');
    delete (window as { speechSynthesis?: unknown }).speechSynthesis;
    try {
      render(<DrawerHarness bridge={bridge} />);

      const drawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
      const body = drawer.querySelector('.bn-drawer-body') as HTMLElement;
      const bodyText = body.textContent || '';

      // Zero-config local alerts & theme section appears BEFORE voice phone section
      const localIdx = bodyText.indexOf('1. 零门槛即时提醒与外观');
      const voiceIdx = bodyText.indexOf('2. 紧急语音电话直呼');
      expect(localIdx).toBeGreaterThanOrEqual(0);
      expect(voiceIdx).toBeGreaterThan(localIdx);

      // Theme buttons inside drawer
      const lightBtn = screen.getByRole('button', { name: '外观：浅色模式' });
      const darkBtn = screen.getByRole('button', { name: '外观：深色模式' });
      expect(darkBtn).toHaveAttribute('aria-pressed', 'true');
      expect(lightBtn).toHaveAttribute('aria-pressed', 'false');
      await user.click(lightBtn);
      await waitFor(() => {
        expect(lightBtn).toHaveAttribute('aria-pressed', 'true');
      });

      // No raw developer jargon in visible drawer copy
      expect(bodyText).not.toMatch(/Android WebView|网页人声 TTS|WakeLock/);

      // HelpTips explain PushPlus, Feishu Webhook, WxPusher, ntfy, CoinGlass
      for (const tipName of [
        '解释：PushPlus 密钥',
        '解释：飞书群机器人地址',
        '解释：WxPusher 应用令牌与 UID',
        '解释：ntfy 强提醒频道',
        '解释：CoinGlass 开放接口密钥',
      ]) {
        expect(screen.getByRole('button', { name: tipName })).toBeInTheDocument();
      }
    } finally {
      if (prevSpeechDesc) {
        Object.defineProperty(window, 'speechSynthesis', prevSpeechDesc);
      }
    }
  });

  it('persists global phone storm cooldown, text burst cooldown, DND hours, and resets via default button (#600)', async () => {
    const user = userEvent.setup();
    const { bridge } = makeHarnessBridge();
    render(<DrawerHarness bridge={bridge} />);

    const globalPhoneInput = (await screen.findByLabelText('全市场电话防风暴冷却秒数')) as HTMLInputElement;
    const textCooldownInput = screen.getByLabelText('文本通道高频聚合冷却秒数') as HTMLInputElement;
    expect(globalPhoneInput.value).toBe('60');
    expect(textCooldownInput.value).toBe('30');

    await user.clear(globalPhoneInput);
    await user.type(globalPhoneInput, '120');
    fireEvent.blur(globalPhoneInput);
    expect(globalPhoneInput.value).toBe('120');

    await user.clear(textCooldownInput);
    await user.type(textCooldownInput, '45');
    fireEvent.blur(textCooldownInput);
    expect(textCooldownInput.value).toBe('45');

    const dndToggle = screen.getByLabelText('启用夜间勿扰时段') as HTMLInputElement;
    expect(dndToggle.checked).toBe(false);
    await user.click(dndToggle);
    expect(dndToggle.checked).toBe(true);

    const startTimeInput = screen.getByLabelText('勿扰开始时间') as HTMLInputElement;
    const endTimeInput = screen.getByLabelText('勿扰结束时间') as HTMLInputElement;
    fireEvent.change(startTimeInput, { target: { value: '22:30' } });
    fireEvent.change(endTimeInput, { target: { value: '06:45' } });
    expect(startTimeInput.value).toBe('22:30');
    expect(endTimeInput.value).toBe('06:45');

    await user.click(screen.getByRole('button', { name: '恢复默认防骚扰参数' }));
    await waitFor(() => {
      expect(globalPhoneInput.value).toBe('60');
      expect(textCooldownInput.value).toBe('30');
      expect(dndToggle.checked).toBe(false);
    });
  }, 15000);
});
