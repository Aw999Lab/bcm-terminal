import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { SignalToast } from '../windows/alert-overlay/SignalToast';

describe('Feishu continuous alarm stop UI (#660)', () => {
  it('renders stop button on SignalToast when continuous alarm is active and invokes stop handler', () => {
    const onStop = vi.fn();
    render(
      <SignalToast
        event={{
          id: 'ev-1',
          category: 'TraderAction',
          severity: 'CriticalPhone',
          cooldown_key: 'trader:p1:CLUSDT:Long:entry',
          title: '[鎏渊] CLUSDT 新开多 1000.0000',
          summary: '开仓均价 80.00 · 标记价 80.10',
          symbol: 'CLUSDT',
          timestamp_ms: 1_700_000_000_000,
        }}
        feishuAlarm={{
          active: true,
          ring_count: 3,
          interval_secs: 15,
          started_at_ms: 1_700_000_000_000,
          event_count: 1,
          latest_title: '[鎏渊] CLUSDT 新开多 1000.0000',
          latest_summary: '开仓均价 80.00',
          latest_symbol: 'CLUSDT',
        }}
        onStopFeishuAlarm={onStop}
      />,
    );

    expect(screen.getByText(/飞书闹钟持续响铃中/)).toBeTruthy();
    const stopBtn = screen.getByTestId('overlay-stop-feishu-alarm-btn');
    fireEvent.click(stopBtn);
    expect(onStop).toHaveBeenCalledTimes(1);
  });
});
