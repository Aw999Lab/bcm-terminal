import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { AppSettings, BcmBridge, SecretStatus } from '../../bridge/types';
import { NotificationAndNetDrawer } from './NotificationAndNetDrawer';

function makeSettings(): AppSettings {
  return {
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
    global_phone_cooldown_secs: 60,
    text_cooldown_secs: 30,
    dnd_enabled: false,
    dnd_start_minute: 23 * 60,
    dnd_end_minute: 7 * 60,
    dnd_allow_priority: false,
  };
}

function makeSecretStatus(): SecretStatus {
  return {
    has_feishu_webhook: false,
    has_pushplus_token: false,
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
    feishu_webhook_masked: '<empty>',
    pushplus_token_masked: '<empty>',
    wxpusher_app_token_masked: '<empty>',
    wxpusher_uid_masked: '<empty>',
    miaotixing_id_masked: '<empty>',
    ntfy_topic_url_masked: '<empty>',
    coinglass_api_key_masked: '<empty>',
    binance_readonly_api_key_masked: '<empty>',
    binance_readonly_api_secret_masked: '<empty>',
    binance_testnet_api_key_masked: '<empty>',
    binance_testnet_api_secret_masked: '<empty>',
    ai_filter_api_key_masked: '<empty>',
    secret_storage_backend: 'test-backend',
  };
}

describe('NotificationAndNetDrawer backup & diagnostic export (#358)', () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it('exports encrypted backup with localStorage prefs, previews/imports backup with merge, and generates redacted diagnostic report', async () => {
    const user = userEvent.setup();
    window.localStorage.setItem(
      'bcm_academy_completed_v1',
      JSON.stringify({ version: 1, completedIds: ['lesson-01'], quizSelection: { 'lesson-01': 0 } }),
    );
    window.localStorage.setItem(
      'bcm_futures_copy_sizer_v1',
      JSON.stringify({ version: 1, prefs: { capitalInput: '2000' } }),
    );

    const exportConfigBackup = vi.fn().mockResolvedValue({
      filename: 'bcm-terminal-backup-v0.5.37-1000.bcmbackup',
      content: '{"magic":"BCM-BACKUP-V1","encrypted":true}',
      encrypted: true,
      summary: {
        has_settings: true,
        has_anomaly_config: true,
        watched_traders_count: 2,
        price_alert_rules_count: 1,
        watched_square_creators_count: 1,
        square_bookmarks_count: 3,
        has_strategy_state: true,
        has_meme_sniper_state: false,
        secrets_count: 2,
        has_academy_progress: true,
        has_copy_sizer_prefs: true,
      },
    });
    const previewConfigBackup = vi.fn().mockResolvedValue({
      format_version: 1,
      app_version: '0.5.37',
      exported_at_ms: 1000,
      encrypted: true,
      locked: false,
      summary: {
        has_settings: true,
        has_anomaly_config: true,
        watched_traders_count: 2,
        price_alert_rules_count: 1,
        watched_square_creators_count: 1,
        square_bookmarks_count: 3,
        has_strategy_state: true,
        has_meme_sniper_state: false,
        secrets_count: 2,
        has_academy_progress: true,
        has_copy_sizer_prefs: true,
      },
      secret_keys: ['feishu_webhook'],
    });
    const importConfigBackup = vi.fn().mockResolvedValue({
      mode: 'merge',
      app_version: '0.5.37',
      summary: {
        has_settings: true,
        has_anomaly_config: true,
        watched_traders_count: 2,
        price_alert_rules_count: 1,
        watched_square_creators_count: 1,
        square_bookmarks_count: 3,
        has_strategy_state: true,
        has_meme_sniper_state: false,
        secrets_count: 2,
        has_academy_progress: true,
        has_copy_sizer_prefs: true,
      },
      imported_secrets_count: 2,
      proxy_reset_to_direct: false,
      local_prefs: {
        academy_completed_json: JSON.stringify({
          version: 1,
          completedIds: ['lesson-02'],
          quizSelection: { 'lesson-02': 1 },
        }),
        futures_copy_sizer_json: null,
      },
    });
    const exportDiagnosticReport = vi.fn().mockResolvedValue({
      filename: 'bcm-terminal-diagnostics-v0.5.37-1000.md',
      generated_at_ms: 1000,
      app_version: '0.5.37',
      platform: 'macos/aarch64',
      runtime_profile: 'primary',
      db_degraded: false,
      worker_panic_count: 0,
      recent_logs_count: 3,
      markdown_text: '# BCM Terminal 脱敏诊断报告\n- 应用版本: `v0.5.37`',
    });

    const onBackupRestored = vi.fn();
    const bridge = {
      getSettings: vi.fn().mockResolvedValue(makeSettings()),
      saveSettings: vi.fn().mockResolvedValue(undefined),
      getSecretStatus: vi.fn().mockResolvedValue(makeSecretStatus()),
      saveSecret: vi.fn().mockResolvedValue(undefined),
      testChannel: vi.fn(),
      probeEndpoints: vi.fn().mockResolvedValue([]),
      getEndpointHealth: vi.fn().mockResolvedValue([]),
      listAlerts: vi.fn().mockResolvedValue([]),
      triggerDemoAlert: vi.fn(),
      dismissOverlay: vi.fn(),
      getInitialTicks: vi.fn().mockResolvedValue([]),
      onTickerBatch: vi.fn().mockResolvedValue(() => {}),
      onAlertEvent: vi.fn().mockResolvedValue(() => {}),
      onAlertToastSilentUpdate: vi.fn().mockResolvedValue(() => {}),
      queryCopyLobby: vi.fn(),
      getCachedCopyLobby: vi.fn(),
      getTraderSnapshot: vi.fn(),
      getCachedTraderSnapshots: vi.fn(),
      listWatchedTraders: vi.fn().mockResolvedValue([]),
      upsertWatchedTrader: vi.fn(),
      removeWatchedTrader: vi.fn(),
      onTraderSnapshotUpdated: vi.fn().mockResolvedValue(() => {}),
      getDerivativesOverview: vi.fn(),
      listElfAnomalies: vi.fn().mockResolvedValue([]),
      getAnomalyRuleConfig: vi.fn(),
      saveAnomalyRuleConfig: vi.fn(),
      listPriceAlertRules: vi.fn().mockResolvedValue([]),
      upsertPriceAlertRule: vi.fn(),
      deletePriceAlertRule: vi.fn(),
      onElfAnomalyEvent: vi.fn().mockResolvedValue(() => {}),
      onLiquidationTick: vi.fn().mockResolvedValue(() => {}),
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
      getFuturesMarketSnapshot: vi.fn(),
      subscribeFuturesMarket: vi.fn(),
      onFuturesKlineUpdate: vi.fn().mockResolvedValue(() => {}),
      onFuturesDepthUpdate: vi.fn().mockResolvedValue(() => {}),
      onFuturesTradeTick: vi.fn().mockResolvedValue(() => {}),
      onFuturesMarkPriceUpdate: vi.fn().mockResolvedValue(() => {}),
      querySquareFeed: vi.fn(),
      getSquareComments: vi.fn(),
      listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
      upsertWatchedSquareCreator: vi.fn(),
      removeWatchedSquareCreator: vi.fn(),
      listSquareBookmarks: vi.fn().mockResolvedValue([]),
      toggleSquareBookmark: vi.fn(),
      listCachedSquarePosts: vi.fn().mockResolvedValue([]),
      onSquareNewPost: vi.fn().mockResolvedValue(() => {}),
      getPersonalAccountSnapshot: vi.fn(),
      comparePersonalWithTrader: vi.fn(),
      checkAppUpdate: vi.fn(),
      installAppUpdate: vi.fn(),
      onAppUpdateProgress: vi.fn().mockResolvedValue(() => {}),
      getRuntimeProfile: vi.fn(),
      getStrategyState: vi.fn(),
      saveStrategyConfig: vi.fn(),
      runStrategyBacktest: vi.fn(),
      compareStrategyPresets: vi.fn(),
      resetPaperPortfolio: vi.fn(),
      triggerStrategyKillSwitch: vi.fn(),
      testTestnetConnection: vi.fn(),
      onStrategyStateUpdated: vi.fn().mockResolvedValue(() => {}),
      getMemeRadarState: vi.fn(),
      saveMemeSniperConfig: vi.fn(),
      scanGoldenDogsNow: vi.fn(),
      paperSnipeGoldenDog: vi.fn(),
      closePaperMemePosition: vi.fn(),
      resetPaperMemePortfolio: vi.fn(),
      onMemeRadarUpdated: vi.fn().mockResolvedValue(() => {}),
      openExternalUrl: vi.fn(),
      exportConfigBackup,
      previewConfigBackup,
      importConfigBackup,
      exportDiagnosticReport,
    } as unknown as BcmBridge;

    render(
      <NotificationAndNetDrawer
        open={true}
        initialTab="update"
        onClose={() => {}}
        settings={makeSettings()}
        settingsReady={true}
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
        bridge={bridge}
        appVersion="0.5.37"
        initialSecretStatus={makeSecretStatus()}
        onBackupRestored={onBackupRestored}
      />,
    );

    const dialog = screen.getByRole('dialog');
    // Exporting with include_secrets=true and empty passphrase must warn locally
    await user.click(within(dialog).getByRole('button', { name: '导出配置备份 (.bcmbackup)' }));
    expect(within(dialog).getByRole('alert')).toHaveTextContent('必须填写备份加密口令');
    expect(exportConfigBackup).not.toHaveBeenCalled();

    // Fill passphrase and export
    await user.type(within(dialog).getByLabelText('备份加密口令'), 'strong-pass-358');
    await user.click(within(dialog).getByRole('button', { name: '导出配置备份 (.bcmbackup)' }));
    expect(exportConfigBackup).toHaveBeenCalledWith(
      expect.objectContaining({
        include_secrets: true,
        passphrase: 'strong-pass-358',
        local_prefs: expect.objectContaining({
          academy_completed_json: expect.stringContaining('lesson-01'),
          futures_copy_sizer_json: expect.stringContaining('2000'),
        }),
      }),
    );

    // Upload a .bcmbackup file, preview, and import in merge mode
    const fileInput = within(dialog).getByLabelText('选择备份文件');
    const mockFile = new File(['{"magic":"BCM-BACKUP-V1"}'], 'test.bcmbackup', {
      type: 'application/json',
    });
    await user.upload(fileInput, mockFile);
    await user.type(within(dialog).getByLabelText('导入解密口令'), 'strong-pass-358');
    await user.click(within(dialog).getByRole('button', { name: '预览备份内容' }));
    expect(previewConfigBackup).toHaveBeenCalledWith('{"magic":"BCM-BACKUP-V1"}', 'strong-pass-358');
    expect(within(dialog).getByTestId('backup-preview-summary')).toHaveTextContent('跟单员 2 名');

    await user.click(within(dialog).getByRole('button', { name: '确认导入恢复' }));
    expect(importConfigBackup).toHaveBeenCalledWith('{"magic":"BCM-BACKUP-V1"}', 'strong-pass-358', 'merge');
    expect(onBackupRestored).toHaveBeenCalledTimes(1);

    // Merged localStorage must preserve lesson-01 and include lesson-02
    const mergedAcademy = JSON.parse(window.localStorage.getItem('bcm_academy_completed_v1') || '{}');
    expect(mergedAcademy.completedIds).toEqual(['lesson-01', 'lesson-02']);

    // Diagnostic report
    await user.click(within(dialog).getByRole('button', { name: '生成脱敏诊断报告' }));
    expect(exportDiagnosticReport).toHaveBeenCalledTimes(1);
    expect(within(dialog).getByTestId('diagnostic-report-preview')).toHaveTextContent('v0.5.37');
  }, 15_000);
});
