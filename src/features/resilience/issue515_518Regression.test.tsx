import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { App } from '../../App';
import { defaultBridge } from '../../bridge/client';
import type {
  AndroidNotificationStatusEvent,
  AppSettings,
  BcmBridge,
  MobileMonitoringStatus,
  SecretBatchEntry,
  SecretStatus,
} from '../../bridge/types';
import { NotificationAndNetDrawer } from '../settings/NotificationAndNetDrawer';
import { AutoStrategyView } from '../strategy/AutoStrategyView';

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
  android_bg_keepalive_enabled: false,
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

describe('Issues #515 & #518 Resilience Regression', () => {
  it('saves paired WxPusher, readonly API, and Testnet API credentials atomically via saveSecretsBatch (#518)', async () => {
    const user = userEvent.setup();
    const baseStrategyState = await defaultBridge.getStrategyState();
    const saveSecret = vi.fn().mockResolvedValue(undefined);
    const saveSecretsBatch = vi.fn().mockResolvedValue(undefined);
    const bridge: BcmBridge = {
      ...defaultBridge,
      saveSecret,
      saveSecretsBatch,
      getSecretStatus: vi.fn().mockResolvedValue({ ...EMPTY_SECRETS }),
      getStrategyState: vi.fn().mockResolvedValue(baseStrategyState),
    };

    const { unmount } = render(
      <NotificationAndNetDrawer
        open={true}
        initialTab="notify"
        onClose={vi.fn()}
        settings={BASE_SETTINGS}
        settingsReady={true}
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
        bridge={bridge}
      />,
    );

    await user.type(await screen.findByLabelText('WxPusher AppToken'), 'AT_test_token_1');
    await user.type(screen.getByLabelText('WxPusher UID'), 'UID_test_1');
    await user.click(screen.getByRole('button', { name: '保存 WxPusher 配置' }));

    await waitFor(() => {
      expect(saveSecretsBatch).toHaveBeenCalledWith([
        { key: 'wxpusher_app_token', value: 'AT_test_token_1' },
        { key: 'wxpusher_uid', value: 'UID_test_1' },
      ]);
    });
    expect(saveSecret).not.toHaveBeenCalled();

    // Switch to readonly API tab and save paired readonly key + secret atomically
    await user.click(screen.getByRole('tab', { name: '只读 API 对照' }));
    await user.type(screen.getByLabelText('Binance 只读 API Key'), 'ro_key_123');
    await user.type(screen.getByLabelText('Binance 只读 API Secret'), 'ro_sec_456');
    await user.click(screen.getByRole('button', { name: '保存只读 API 密钥' }));

    await waitFor(() => {
      expect(saveSecretsBatch).toHaveBeenCalledWith([
        { key: 'binance_readonly_api_key', value: 'ro_key_123' },
        { key: 'binance_readonly_api_secret', value: 'ro_sec_456' },
      ]);
    });
    expect(saveSecret).not.toHaveBeenCalled();
    unmount();

    // AutoStrategyView Testnet API Key + Secret atomic save
    const saveBatchStrategy = vi.fn(async (_entries: SecretBatchEntry[]) => {});
    const strategyBridge: BcmBridge = {
      ...bridge,
      saveSecretsBatch: saveBatchStrategy,
    };
    render(
      <AutoStrategyView
        bridge={strategyBridge}
        proxyMode={BASE_SETTINGS.proxy_mode}
        initialCache={{
          state: baseStrategyState,
          stateUpdatedAtMs: Date.now(),
          secretStatus: EMPTY_SECRETS,
          secretStatusUpdatedAtMs: Date.now(),
          reports: [],
          selectedReportPreset: 'RegimeAdaptive',
          btSymbol: 'BTCUSDT',
          btInterval: '15m',
        }}
      />,
    );

    await user.click(await screen.findByRole('button', { name: '配置 Testnet API 与 AI 过滤' }));
    await user.type(screen.getByPlaceholderText('输入 Testnet API Key（仅测试网）'), 'tn_key_atomic');
    await user.type(screen.getByPlaceholderText('输入 Testnet API Secret'), 'tn_sec_atomic');
    await user.click(screen.getByRole('button', { name: '保存加密密钥' }));

    await waitFor(() => {
      expect(saveBatchStrategy).toHaveBeenCalledWith([
        { key: 'binance_testnet_api_key', value: 'tn_key_atomic' },
        { key: 'binance_testnet_api_secret', value: 'tn_sec_atomic' },
      ]);
    });
    expect(saveSecret).not.toHaveBeenCalled();
  }, 15000);

  it('syncs Android keepalive toggle from live foregroundServiceActive and shows 6h timeout warning (#515)', async () => {
    let emitMobileStatus: ((st: MobileMonitoringStatus) => void) | null = null;
    const bridge: BcmBridge = {
      ...defaultBridge,
      getSecretStatus: vi.fn().mockResolvedValue({ ...EMPTY_SECRETS }),
      getMobileMonitoringStatus: vi.fn().mockResolvedValue({
        supported: true,
        postNotificationsGranted: true,
        foregroundServiceActive: true,
        ignoringBatteryOptimizations: true,
        sdkInt: 35,
      }),
      onMobileMonitoringStatus: vi.fn().mockImplementation(async (cb) => {
        emitMobileStatus = cb;
        return () => {
          emitMobileStatus = null;
        };
      }),
    };

    render(
      <NotificationAndNetDrawer
        open={true}
        initialTab="notify"
        onClose={vi.fn()}
        settings={{ ...BASE_SETTINGS, android_bg_keepalive_enabled: true }}
        settingsReady={true}
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
        bridge={bridge}
      />,
    );

    const toggle = (await screen.findByLabelText('开启安卓后台保活前台服务')) as HTMLInputElement;
    expect(toggle.checked).toBe(true);
    expect(screen.queryByTestId('android-timeout-warning')).not.toBeInTheDocument();

    // Simulate Android 15+ 6-hour dataSync onTimeout event pushed from Rust
    await act(async () => {
      emitMobileStatus?.({
        supported: true,
        postNotificationsGranted: true,
        foregroundServiceActive: false,
        ignoringBatteryOptimizations: true,
        sdkInt: 35,
        lastStopReason: 'timeout_data_sync_6h',
      });
    });

    await waitFor(() => {
      expect(toggle.checked).toBe(false);
      expect(screen.getByTestId('android-timeout-warning')).toHaveTextContent('6 小时');
    });
  });

  it('auto-requests Android 13+ notification permission on startup and surfaces notification failure banner (#515)', async () => {
    window.localStorage.clear();
    let emitAndroidNotif: ((ev: AndroidNotificationStatusEvent) => void) | null = null;
    const requestMobileNotificationPermission = vi.fn().mockResolvedValue({
      supported: true,
      postNotificationsGranted: false,
      foregroundServiceActive: false,
      ignoringBatteryOptimizations: false,
      sdkInt: 34,
    });
    const bridge: BcmBridge = {
      ...defaultBridge,
      getMobileMonitoringStatus: vi.fn().mockResolvedValue({
        supported: true,
        postNotificationsGranted: false,
        foregroundServiceActive: false,
        ignoringBatteryOptimizations: false,
        sdkInt: 34,
      }),
      requestMobileNotificationPermission,
      onAndroidNotificationStatus: vi.fn().mockImplementation(async (cb) => {
        emitAndroidNotif = cb;
        return () => {
          emitAndroidNotif = null;
        };
      }),
    };

    render(<App bridge={bridge} />);

    await waitFor(() => {
      expect(requestMobileNotificationPermission).toHaveBeenCalledTimes(1);
    });
    const banner = await screen.findByTestId('android-mobile-alert-banner');
    expect(banner).toHaveTextContent('通知权限');
    expect(within(banner).getByRole('button', { name: '开启通知权限' })).toBeInTheDocument();

    await act(async () => {
      emitAndroidNotif?.({
        posted: false,
        permissionGranted: false,
        error: 'Android 系统通知权限未授予，实盘告警无法弹出状态栏通知',
      });
    });
    expect(screen.getByTestId('android-mobile-alert-banner')).toHaveTextContent(
      '实盘告警无法弹出状态栏通知',
    );
  });
});
