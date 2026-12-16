import { useState } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ErrorBoundary } from './ErrorBoundary';

function Bomb({ explode }: { explode: boolean }) {
  if (explode) {
    throw new Error('模拟 NaN 渲染崩溃');
  }
  return <div>正常内容</div>;
}

describe('ErrorBoundary (#266)', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('catches child render errors and recovers on retry button click', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    function Wrapper() {
      const [shouldExplode, setShouldExplode] = useState(true);
      return (
        <ErrorBoundary
          scope="page"
          pageLabel="合约图表工作台"
          onReset={() => setShouldExplode(false)}
        >
          <Bomb explode={shouldExplode} />
        </ErrorBoundary>
      );
    }

    render(<Wrapper />);
    expect(screen.getByTestId('page-error-boundary')).toBeInTheDocument();
    expect(screen.getByText('合约图表工作台加载异常')).toBeInTheDocument();
    expect(screen.getByText(/模拟 NaN 渲染崩溃/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: '重试恢复' }));
    expect(screen.getByText('正常内容')).toBeInTheDocument();
  });

  it('automatically clears error state when resetKey changes', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const { rerender } = render(
      <ErrorBoundary scope="page" pageLabel="带单监控大厅" resetKey="copy">
        <Bomb explode={true} />
      </ErrorBoundary>,
    );
    expect(screen.getByText('带单监控大厅加载异常')).toBeInTheDocument();

    rerender(
      <ErrorBoundary scope="page" pageLabel="合约图表工作台" resetKey="futures">
        <Bomb explode={false} />
      </ErrorBoundary>,
    );
    expect(screen.getByText('正常内容')).toBeInTheDocument();
  });

  it('clears disposable UI cache keys while preserving Academy progress in global scope fallback action (#390)', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    window.localStorage.setItem('bcm_futures_copy_sizer_v1', '{"capitalInput":"1000"}');
    window.localStorage.setItem('bcm.ignored_update_version', '0.5.0');
    window.localStorage.setItem('bcm.onboarding_dismissed_v1', '1');
    window.localStorage.setItem('bcm.android_notif_perm_prompted', '1');
    window.localStorage.setItem(
      'bcm_academy_completed_v1',
      JSON.stringify({ version: 1, completedIds: ['lesson-01', 'lesson-02'] }),
    );
    const onReset = vi.fn();

    render(
      <ErrorBoundary scope="global" onReset={onReset}>
        <Bomb explode={true} />
      </ErrorBoundary>,
    );

    expect(screen.getByTestId('global-error-boundary')).toBeInTheDocument();
    expect(screen.getByText('客户端界面运行异常')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '清理视图缓存并刷新' }));
    expect(window.localStorage.getItem('bcm_futures_copy_sizer_v1')).toBeNull();
    expect(window.localStorage.getItem('bcm.ignored_update_version')).toBeNull();
    expect(window.localStorage.getItem('bcm.onboarding_dismissed_v1')).toBeNull();
    expect(window.localStorage.getItem('bcm.android_notif_perm_prompted')).toBeNull();
    expect(window.localStorage.getItem('bcm_academy_completed_v1')).toContain('lesson-01');
    expect(onReset).toHaveBeenCalledTimes(1);
  });

  it('supports page-level cache clear & retry with profile-scoped cacheKeys (#638)', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    window.localStorage.setItem(
      'bcm_academy_completed_v1:profile:dogfood',
      '{corrupt-academy-cache',
    );
    window.localStorage.setItem('bcm_academy_completed_v1', '{"version":1,"completedIds":["lesson-01"]}');

    function PageWrapper() {
      const [shouldExplode, setShouldExplode] = useState(true);
      return (
        <ErrorBoundary
          scope="page"
          pageLabel="交易学院"
          storageProfile="dogfood"
          cacheKeys={['bcm_academy_completed_v1']}
          onReset={() => setShouldExplode(false)}
        >
          <Bomb explode={shouldExplode} />
        </ErrorBoundary>
      );
    }

    render(<PageWrapper />);
    expect(screen.getByTestId('page-error-boundary')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '清理视图缓存并重试' }));
    expect(window.localStorage.getItem('bcm_academy_completed_v1:profile:dogfood')).toBeNull();
    expect(window.localStorage.getItem('bcm_academy_completed_v1')).toContain('lesson-01');
    expect(screen.getByText('正常内容')).toBeInTheDocument();
  });

  it('redacts local filesystem paths and proxy credentials in displayed errorMessage (#411)', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const winDir = 'Users';
    function LeakBomb(): null {
      throw new Error(
        `read C:\\${winDir}\\alice\\secret.json failed via https://bob:s3cr3t@proxy.example.com:8443`,
      );
    }
    render(
      <ErrorBoundary scope="page" pageLabel="测试模块">
        <LeakBomb />
      </ErrorBoundary>,
    );
    const alert = screen.getByTestId('page-error-boundary');
    expect(alert.textContent).not.toContain('alice');
    expect(alert.textContent).not.toContain('bob');
    expect(alert.textContent).not.toContain('s3cr3t');
    expect(alert.textContent).not.toContain(winDir);
    expect(alert.textContent).toContain('https://***@proxy.example.com:8443');
    expect(alert.textContent).toContain('[本地路径已脱敏]');
  });

  it('localizes weak-network dynamic import chunk failures into Chinese guidance (#577)', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    function ChunkBomb(): null {
      throw new Error('Failed to fetch dynamically imported module: https://example.com/assets/Strategy.js');
    }
    render(
      <ErrorBoundary scope="page" pageLabel="AI 策略与回测">
        <ChunkBomb />
      </ErrorBoundary>,
    );
    const alert = screen.getByTestId('page-error-boundary');
    expect(alert.textContent).toContain('页面模块加载失败');
    expect(alert.textContent).not.toContain('Failed to fetch dynamically imported module');
  });

  it('redacts local paths and embedded proxy credentials in console.error logs (#544)', () => {
    const errSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const winDir = 'Users';
    function SecretLeakBomb(): null {
      throw new Error(
        `open C:\\${winDir}\\alice\\token.txt failed via https://bob:s3cr3t@proxy.example.com:8443`,
      );
    }
    render(
      <ErrorBoundary scope="page" pageLabel="脱敏测试">
        <SecretLeakBomb />
      </ErrorBoundary>,
    );
    const boundaryLogs = errSpy.mock.calls
      .filter((args) => args[0] === '[BCM ErrorBoundary]')
      .map((args) => args.map((v) => String(v ?? '')).join(' '))
      .join('\n');
    expect(boundaryLogs).toContain('[BCM ErrorBoundary]');
    expect(boundaryLogs).not.toContain('alice');
    expect(boundaryLogs).not.toContain('bob');
    expect(boundaryLogs).not.toContain('s3cr3t');
    expect(boundaryLogs).toContain('https://***@proxy.example.com:8443');
    expect(boundaryLogs).toContain('[本地路径已脱敏]');
  });
});
