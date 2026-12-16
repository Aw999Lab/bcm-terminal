import { useState } from 'react';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { defaultBridge } from '../bridge/client';
import type {
  AppSettings,
  BcmBridge,
  SecretStatus,
  SquarePost,
  TraderFullSnapshot,
  WatchedSquareCreatorRecord,
  WatchedTraderRecord,
} from '../bridge/types';
import { DEMO_SQUARE_POSTS, DEMO_TRADER_SNAPSHOTS } from '../bridge/demoFixtures';
import { NotificationAndNetDrawer } from './settings/NotificationAndNetDrawer';
import { CopyTradingView } from './copy-trading/CopyTradingView';
import { LeadTraderDetailView } from './copy-trading/LeadTraderDetailView';
import { SquareView } from './square/SquareView';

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
  personal_readonly_api_enabled: true,
  ntfy_enabled: false,
  alert_sound_mode: 'chime_and_voice',
  android_bg_keepalive_enabled: false,
};

const ALL_CONFIGURED_SECRETS: SecretStatus = {
  has_feishu_webhook: true,
  has_pushplus_token: true,
  has_wxpusher_app_token: true,
  has_wxpusher_uid: true,
  has_miaotixing_id: true,
  has_ntfy_topic_url: true,
  has_coinglass_api_key: true,
  has_binance_readonly_api_key: true,
  has_binance_readonly_api_secret: true,
  has_binance_testnet_api_key: false,
  has_binance_testnet_api_secret: false,
  has_ai_filter_api_key: false,
  feishu_webhook_masked: 'fs****99',
  pushplus_token_masked: 'pp****12',
  wxpusher_app_token_masked: 'wx****34',
  wxpusher_uid_masked: 'uid****56',
  miaotixing_id_masked: 'mt****78',
  ntfy_topic_url_masked: 'nt****90',
  coinglass_api_key_masked: 'cg****11',
  binance_readonly_api_key_masked: 'bn****22',
  binance_readonly_api_secret_masked: 'sec****33',
  binance_testnet_api_key_masked: '',
  binance_testnet_api_secret_masked: '',
  ai_filter_api_key_masked: '',
  secret_storage_backend: 'MockVault',
};

function deferred<T>() {
  let resolve!: (val: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe('Issue #635 regressions', () => {
  it('requires 2-step confirmation for WxPusher/ntfy clear, handles Escape cancel without closing drawer, and disables all secret save/clear buttons while pending', async () => {
    const user = userEvent.setup();
    const pendingSave = deferred<void>();
    const onClose = vi.fn();
    const saveSecret = vi.fn().mockImplementation(() => pendingSave.promise);
    const saveSecretsBatch = vi.fn().mockResolvedValue(undefined);
    const bridge: BcmBridge = {
      ...defaultBridge,
      saveSecret,
      saveSecretsBatch,
      getSecretStatus: vi.fn().mockResolvedValue(ALL_CONFIGURED_SECRETS),
    };

    const { rerender } = render(
      <NotificationAndNetDrawer
        open
        initialTab="notify"
        onClose={onClose}
        bridge={bridge}
        settings={BASE_SETTINGS}
        settingsReady
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
        initialEndpoints={[]}
        onEndpointsUpdated={vi.fn()}
        initialSecretStatus={ALL_CONFIGURED_SECRETS}
      />,
    );

    // 1) WxPusher & ntfy clear require 2-step confirmation and support cancel & Escape without closing drawer
    const clearWxBtn = await screen.findByRole('button', { name: '清除 WxPusher 配置' });
    await user.click(clearWxBtn);
    expect(saveSecretsBatch).not.toHaveBeenCalled();
    await user.keyboard('{Escape}');
    expect(onClose).not.toHaveBeenCalled();
    expect(saveSecretsBatch).not.toHaveBeenCalled();
    const restoredWxBtn = await screen.findByRole('button', { name: '清除 WxPusher 配置' });
    await waitFor(() => expect(document.activeElement).toBe(restoredWxBtn));

    await user.click(restoredWxBtn);
    await user.click(screen.getByRole('button', { name: '取消' }));
    expect(saveSecretsBatch).not.toHaveBeenCalled();

    await user.click(screen.getByRole('button', { name: '清除 WxPusher 配置' }));
    await user.click(screen.getByRole('button', { name: '确认清除 WxPusher 配置' }));
    await waitFor(() =>
      expect(saveSecretsBatch).toHaveBeenCalledWith([
        { key: 'wxpusher_app_token', value: '' },
        { key: 'wxpusher_uid', value: '' },
      ]),
    );

    await user.click(screen.getByRole('button', { name: '清除 ntfy 配置' }));
    expect(saveSecret).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '确认清除 ntfy 配置' }));
    await waitFor(() =>
      expect(saveSecret).toHaveBeenCalledWith('ntfy_topic_url', ''),
    );

    // 2) While saveSecret is pending, ALL secret save & clear buttons on notify & api tabs are disabled
    const notifySaveLabels = [
      '保存 PushPlus 密钥',
      '保存喵提醒密钥',
      '保存飞书配置',
      '保存 WxPusher 配置',
      '保存 ntfy 配置',
      '保存 CoinGlass 密钥',
    ];
    const notifyClearLabels = [
      '清除 PushPlus 密钥',
      '清除喵提醒密钥',
      '清除飞书 Webhook',
      '清除 WxPusher 配置',
      '清除 ntfy 配置',
      '清除 CoinGlass Key',
    ];
    for (const label of notifySaveLabels) {
      expect(screen.getByRole('button', { name: label })).toBeDisabled();
    }
    for (const label of notifyClearLabels) {
      expect(screen.getByRole('button', { name: label })).toBeDisabled();
    }

    rerender(
      <NotificationAndNetDrawer
        open
        initialTab="api"
        onClose={onClose}
        bridge={bridge}
        settings={BASE_SETTINGS}
        settingsReady
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
        initialEndpoints={[]}
        onEndpointsUpdated={vi.fn()}
        initialSecretStatus={ALL_CONFIGURED_SECRETS}
      />,
    );
    expect(await screen.findByRole('button', { name: '保存只读 API 密钥' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '清除个人 API 密钥' })).toBeDisabled();

    await act(async () => {
      pendingSave.resolve();
    });
    await waitFor(() => {
      expect(screen.getByRole('button', { name: '保存只读 API 密钥' })).not.toBeDisabled();
      expect(screen.getByRole('button', { name: '清除个人 API 密钥' })).not.toBeDisabled();
    });
  }, 15000);

  it('requires 2-step confirmation for LeadTraderDetailView 取消监控 with Escape focus restore and pending disabled state', async () => {
    const user = userEvent.setup();
    const firstPid = Object.keys(DEMO_TRADER_SNAPSHOTS)[0];
    const snap: TraderFullSnapshot = DEMO_TRADER_SNAPSHOTS[firstPid];
    const pendingRemove = deferred<void>();
    const removeSpy = vi.fn().mockImplementation(() => pendingRemove.promise);

    function Harness() {
      const [rec, setRec] = useState<WatchedTraderRecord | undefined>({
        portfolio_id: snap.portfolio_id,
        nickname: snap.nickname,
        avatar_url: null,
        tier: 'VipSubSecond',
        alerts_enabled: true,
        phone_call_enabled: true,
        added_at_ms: 1,
      });
      return (
        <LeadTraderDetailView
          snapshot={snap}
          timeRange="30D"
          onChangeTimeRange={vi.fn()}
          watchedRecord={rec}
          onUpsertWatch={vi.fn().mockResolvedValue(undefined)}
          onRemoveWatch={async () => {
            await removeSpy();
            setRec(undefined);
          }}
          onBack={vi.fn()}
          onJumpToFuturesChart={vi.fn()}
        />
      );
    }

    render(<Harness />);

    const unwatchBtn = screen.getByRole('button', { name: '取消监控' });
    await user.click(unwatchBtn);
    expect(removeSpy).not.toHaveBeenCalled();

    const confirmBtn = screen.getByRole('button', { name: '确认移除' });
    const cancelBtn = screen.getByRole('button', { name: '取消' });
    expect(confirmBtn).toBeInTheDocument();
    expect(cancelBtn).toBeInTheDocument();

    // Escape cancels confirmation and restores focus to 取消监控
    await user.keyboard('{Escape}');
    expect(removeSpy).not.toHaveBeenCalled();
    const restoredBtn = await screen.findByRole('button', { name: '取消监控' });
    await waitFor(() => expect(document.activeElement).toBe(restoredBtn));

    // Confirm triggers onRemoveWatch and disables buttons while pending
    await user.click(restoredBtn);
    await user.click(screen.getByRole('button', { name: '确认移除' }));
    expect(removeSpy).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('button', { name: '重点监控中 (1s)' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '移除中...' })).toBeDisabled();

    await act(async () => {
      pendingRemove.resolve();
    });
    expect(await screen.findByRole('button', { name: '加入重点监控 (1s)' })).toBeInTheDocument();
  }, 15000);

  it('keeps LeadTraderDetailView mounted when pressing Escape on inline 取消监控 confirm inside CopyTradingView', async () => {
    const user = userEvent.setup();
    const firstPid = Object.keys(DEMO_TRADER_SNAPSHOTS)[0];
    const snap: TraderFullSnapshot = DEMO_TRADER_SNAPSHOTS[firstPid];
    const removeSpy = vi.fn().mockResolvedValue([]);

    function CopyHarness() {
      const [watched, setWatched] = useState<WatchedTraderRecord[]>([
        {
          portfolio_id: snap.portfolio_id,
          nickname: snap.nickname,
          avatar_url: null,
          tier: 'StandardSilent',
          alerts_enabled: true,
          phone_call_enabled: false,
          added_at_ms: 1,
        },
      ]);
      const bridge = {
        ...defaultBridge,
        queryCopyLobby: vi.fn().mockResolvedValue({ total: 0, items: [] }),
        getTraderSnapshot: vi.fn().mockResolvedValue(snap),
        removeWatchedTrader: async (pid: string) => {
          await removeSpy(pid);
          const next = watched.filter((w) => w.portfolio_id !== pid);
          setWatched(next);
          return next;
        },
      } as unknown as BcmBridge;
      return (
        <CopyTradingView
          bridge={bridge}
          watched={watched}
          cachedSnapshots={{ [snap.portfolio_id]: snap }}
          onRefreshWatched={setWatched}
          onCacheSnapshot={vi.fn()}
          onSelectTraderForFutures={vi.fn()}
        />
      );
    }

    render(<CopyHarness />);
    await user.click(screen.getByRole('tab', { name: '我的监控 (1)' }));
    await user.click(await screen.findByRole('button', { name: '穿透详情与时间线' }));
    const unwatchBtn = await screen.findByRole('button', { name: '取消监控' });

    await user.click(unwatchBtn);
    expect(screen.getByRole('button', { name: '确认移除' })).toBeInTheDocument();

    // Escape must ONLY cancel inline confirmation, NOT exit LeadTraderDetailView back to lobby
    await user.keyboard('{Escape}');
    expect(removeSpy).not.toHaveBeenCalled();
    expect(screen.getByTestId('ct-back-to-list')).toBeInTheDocument();
    const restoredBtn = await screen.findByRole('button', { name: '取消监控' });
    await waitFor(() => expect(document.activeElement).toBe(restoredBtn));
  }, 15000);

  it('requires 2-step confirmation across all SquareView unwatch entry points (sidebar, feed card, detail header, recommended)', async () => {
    const user = userEvent.setup();
    const post: SquarePost = {
      ...DEMO_SQUARE_POSTS[0],
      id: 'sq-635-1',
      author_id: 'uid-635-1',
      username: 'alpha_635',
      author_name: '测试广场博主',
      body: 'BTC 测试策略信号内容',
      comment_count: 0,
    };
    const initialCreators: WatchedSquareCreatorRecord[] = [
      {
        author_id: 'uid-635-1',
        username: 'alpha_635',
        author_name: '测试广场博主',
        avatar_url: null,
        alerts_enabled: true,
        phone_call_enabled: false,
        last_seen_post_id: null,
        last_seen_post_ts: 0,
        added_at_ms: 1,
      },
    ];
    const removeCreator = vi.fn(async (aid: string) =>
      initialCreators.filter((c) => c.author_id !== aid),
    );
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({ posts: [post], has_more: false, fetched_at_ms: 1 }),
      getSquareComments: vi.fn().mockResolvedValue({ comments: [], has_more: false }),
      listCachedSquarePosts: vi.fn().mockResolvedValue([post]),
      removeWatchedSquareCreator: removeCreator,
    };

    function SquareHarness() {
      const [creators, setCreators] = useState(initialCreators);
      return (
        <SquareView
          bridge={bridge}
          watchedCreators={creators}
          bookmarks={[]}
          cachedPosts={[post]}
          liveNewPosts={[]}
          onRefreshWatchedCreators={setCreators}
          onRefreshBookmarks={vi.fn()}
          onJumpToFuturesChart={vi.fn()}
          proxyMode={{ kind: 'direct_first_auto' }}
        />
      );
    }

    render(<SquareHarness />);

    // 1) Feed card unwatch requires 2-step confirm
    const feedUnwatchBtn = await screen.findByRole('button', { name: '取消监控博主 测试广场博主' });
    await user.click(feedUnwatchBtn);
    expect(removeCreator).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '取消操作 测试广场博主' }));
    expect(removeCreator).not.toHaveBeenCalled();

    // 2) Sidebar recommended creator unwatch requires 2-step confirm
    const recUnwatchBtn = screen.getByRole('button', { name: '取消监控 测试广场博主' });
    await user.click(recUnwatchBtn);
    expect(removeCreator).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '取消操作 测试广场博主' }));
    expect(removeCreator).not.toHaveBeenCalled();

    // 3) Post detail header & sidebar unwatch require 2-step confirm; Escape cancels confirm WITHOUT exiting detail view
    await user.click(screen.getByRole('button', { name: /查看评论/ }));
    const detailHeaderWatchBtn = await screen.findByRole('button', { name: /已监控新帖弹窗/ });
    await user.click(detailHeaderWatchBtn);
    expect(removeCreator).not.toHaveBeenCalled();
    await user.keyboard('{Escape}');
    expect(removeCreator).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
    const restoredDetailWatchBtn = await screen.findByRole('button', { name: /已监控新帖弹窗/ });
    await waitFor(() => expect(document.activeElement).toBe(restoredDetailWatchBtn));

    // Sidebar remove inside detail view also handles Escape without exiting detail view
    await user.click(screen.getByRole('button', { name: '移除监控博主 测试广场博主' }));
    await user.keyboard('{Escape}');
    expect(removeCreator).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '← 返回广场' }));

    // 4) Sidebar watched creator list remove requires 2-step confirm and actually removes on confirm
    const sidebarRemoveBtn = await screen.findByRole('button', { name: '移除监控博主 测试广场博主' });
    await user.click(sidebarRemoveBtn);
    expect(removeCreator).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '确认移除监控博主 测试广场博主' }));
    await waitFor(() => expect(removeCreator).toHaveBeenCalledWith('uid-635-1'));
  }, 15000);

  it('blocks browser preview resetPaperPortfolio when open_positions or active Testnet mode exists', async () => {
    const st = await defaultBridge.getStrategyState();
    if (st.portfolio.open_positions.length > 0) {
      await expect(defaultBridge.resetPaperPortfolio(2000)).rejects.toThrow(/未平仓位/);
    }
    await defaultBridge.triggerStrategyKillSwitch();
    const afterReset = await defaultBridge.resetPaperPortfolio(2000);
    await defaultBridge.saveStrategyConfig({
      ...afterReset.config,
      mode: 'BinanceTestnet',
      auto_enabled: true,
    });
    await expect(defaultBridge.resetPaperPortfolio(3000)).rejects.toThrow(/Testnet/);
    await defaultBridge.triggerStrategyKillSwitch();
    await defaultBridge.saveStrategyConfig({
      ...afterReset.config,
      mode: 'Paper',
      auto_enabled: false,
    });
    await defaultBridge.resetPaperPortfolio(1000);
  });
});
