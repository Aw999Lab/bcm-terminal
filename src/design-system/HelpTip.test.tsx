import { Profiler } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { HelpTip } from './HelpTip';
import './tokens.css';

describe('HelpTip (#195)', () => {
  it('sets pointer-events: none on .bn-help-tip-pop so open tooltips never intercept clicks on nearby ? buttons', async () => {
    const user = userEvent.setup();
    render(
      <div>
        <HelpTip label="术语甲" text="甲的详细说明" />
        <HelpTip label="术语乙" text="乙的详细说明" />
      </div>,
    );

    const btnA = screen.getByRole('button', { name: '解释：术语甲' });
    await user.click(btnA);

    const pop = screen.getByRole('tooltip');
    expect(getComputedStyle(pop).pointerEvents).toBe('none');
  });

  it('switches directly from one pinned HelpTip to another on click, hover, and synthetic/keyboard click without leaving two tooltips open', async () => {
    const user = userEvent.setup();
    render(
      <div>
        <HelpTip label="语音电话防骚扰锁" text="防骚扰说明" />
        <HelpTip label="CoinGlass 8档清算磁吸带" text="清算磁吸带说明" />
        <HelpTip label="纯算仓辅助" text="算仓说明" />
      </div>,
    );

    const btnA = screen.getByRole('button', { name: '解释：语音电话防骚扰锁' });
    const btnB = screen.getByRole('button', { name: '解释：CoinGlass 8档清算磁吸带' });
    const btnC = screen.getByRole('button', { name: '解释：纯算仓辅助' });

    // 1. Pin A by click
    await user.click(btnA);
    expect(screen.getAllByRole('tooltip')).toHaveLength(1);
    expect(screen.getByRole('tooltip')).toHaveTextContent('语音电话防骚扰锁');
    expect(btnA).toHaveAttribute('aria-expanded', 'true');

    // 2. Hovering B while A is pinned must not render two tooltips simultaneously
    await user.hover(btnB);
    expect(screen.getAllByRole('tooltip')).toHaveLength(1);
    expect(screen.getByRole('tooltip')).toHaveTextContent('语音电话防骚扰锁');

    // 3. Clicking B directly closes A and opens B
    await user.click(btnB);
    expect(screen.getAllByRole('tooltip')).toHaveLength(1);
    expect(screen.getByRole('tooltip')).toHaveTextContent('CoinGlass 8档清算磁吸带');
    expect(btnA).toHaveAttribute('aria-expanded', 'false');
    expect(btnB).toHaveAttribute('aria-expanded', 'true');

    // 4. Activating C without mousedown (keyboard Enter / synthetic click) still closes B and opens C
    fireEvent.click(btnC);
    expect(screen.getAllByRole('tooltip')).toHaveLength(1);
    expect(screen.getByRole('tooltip')).toHaveTextContent('纯算仓辅助');
    expect(btnB).toHaveAttribute('aria-expanded', 'false');
    expect(btnC).toHaveAttribute('aria-expanded', 'true');

    // 5. Clicking C again closes it
    await user.click(btnC);
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
  });

  it('closes on Escape (pinned or hovered), outside click, and cleans up shared state when unmounted', async () => {
    const user = userEvent.setup();
    const { unmount } = render(
      <div>
        <div data-testid="outside-blank">空白区</div>
        <HelpTip label="临时术语" text="临时说明" />
      </div>,
    );

    const btn = screen.getByRole('button', { name: '解释：临时术语' });
    await user.hover(btn);
    expect(screen.getByRole('tooltip')).toHaveTextContent('临时术语');

    await user.keyboard('{Escape}');
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();

    // Pinned state closes on Escape
    await user.click(btn);
    expect(screen.getByRole('tooltip')).toBeInTheDocument();
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();

    // Pinned state closes on outside blank-area click
    await user.click(btn);
    expect(screen.getByRole('tooltip')).toBeInTheDocument();
    await user.click(screen.getByTestId('outside-blank'));
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();

    await user.click(btn);
    expect(screen.getByRole('tooltip')).toBeInTheDocument();
    unmount();

    // Freshly mounted HelpTip starts clean
    render(<HelpTip label="新术语" text="新说明" />);
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
  });

  it('anchors upward popovers via bottom offset above the ? button so multi-line text never covers the trigger (#297)', async () => {
    const user = userEvent.setup();
    const origInnerHeight = window.innerHeight;
    Object.defineProperty(window, 'innerHeight', { configurable: true, value: 720 });
    try {
      render(<HelpTip label="底部术语" text="这是一段很长的多行解释文本，确保向上弹出时不遮挡问号触发按钮。" />);
      const btn = screen.getByRole('button', { name: '解释：底部术语' });
      btn.getBoundingClientRect = () =>
        ({
          top: 660,
          bottom: 674,
          left: 200,
          right: 214,
          width: 14,
          height: 14,
          x: 200,
          y: 660,
          toJSON: () => {},
        }) as DOMRect;

      await user.click(btn);
      const pop = screen.getByRole('tooltip');
      expect(pop.style.bottom).toBe(`${720 - 660 + 6}px`);
      expect(pop.style.top).toBe('');
    } finally {
      Object.defineProperty(window, 'innerHeight', { configurable: true, value: origInnerHeight });
    }
  });

  it('only re-renders HelpTip instances whose own open/pinned state changes on hover or click (#420)', async () => {
    const user = userEvent.setup();
    const commits: Record<string, number> = { a: 0, b: 0, c: 0 };
    const onRender = (id: string) => {
      commits[id] = (commits[id] ?? 0) + 1;
    };

    render(
      <div>
        <Profiler id="a" onRender={onRender}>
          <HelpTip label="提示A" text="说明A" />
        </Profiler>
        <Profiler id="b" onRender={onRender}>
          <HelpTip label="提示B" text="说明B" />
        </Profiler>
        <Profiler id="c" onRender={onRender}>
          <HelpTip label="提示C" text="说明C" />
        </Profiler>
      </div>,
    );

    commits.a = 0;
    commits.b = 0;
    commits.c = 0;

    const btnA = screen.getByRole('button', { name: '解释：提示A' });
    const btnB = screen.getByRole('button', { name: '解释：提示B' });

    await user.hover(btnA);
    expect(commits.a).toBeGreaterThan(0);
    expect(commits.b).toBe(0);
    expect(commits.c).toBe(0);

    await user.click(btnA);
    expect(commits.b).toBe(0);
    expect(commits.c).toBe(0);

    const aBeforeSwitch = commits.a;
    await user.click(btnB);
    expect(commits.a).toBeGreaterThan(aBeforeSwitch);
    expect(commits.b).toBeGreaterThan(0);
    expect(commits.c).toBe(0);
  }, 15000);

  it('switches tooltip to next HelpTip when pressing Tab from a pinned HelpTip (#491)', async () => {
    const user = userEvent.setup();
    render(
      <div>
        <HelpTip label="术语甲" text="甲的详细说明" />
        <HelpTip label="术语乙" text="乙的详细说明" />
        <button type="button">后续按钮</button>
      </div>,
    );

    const btnA = screen.getByRole('button', { name: '解释：术语甲' });
    const btnB = screen.getByRole('button', { name: '解释：术语乙' });
    const nextBtn = screen.getByRole('button', { name: '后续按钮' });

    btnA.focus();
    await user.keyboard('{Enter}');
    expect(screen.getByRole('tooltip')).toHaveTextContent('甲的详细说明');
    expect(btnA).toHaveAttribute('aria-expanded', 'true');

    await user.tab();
    expect(btnB).toHaveFocus();
    expect(screen.getByRole('tooltip')).toHaveTextContent('乙的详细说明');
    expect(btnA).toHaveAttribute('aria-expanded', 'false');
    expect(btnB).toHaveAttribute('aria-expanded', 'true');

    // Tabbing away to a normal button closes the tooltip cleanly
    await user.tab();
    expect(nextBtn).toHaveFocus();
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
  }, 15000);

  it('portals tooltip popover to document.body to escape fixed footer stacking context (#563)', async () => {
    const user = userEvent.setup();
    render(
      <footer style={{ position: 'fixed', zIndex: 55, overflow: 'hidden' }}>
        <HelpTip label="底栏术语" text="说明文本必须突破底栏局部堆叠上下文。" />
      </footer>,
    );

    await user.click(screen.getByRole('button', { name: '解释：底栏术语' }));
    const pop = screen.getByRole('tooltip');
    expect(pop.parentElement).toBe(document.body);
  });

  it('enables pointer-events: auto on a pinned HelpTip only when content overflows vertically so users can scroll (#637)', async () => {
    const user = userEvent.setup();
    const origScrollHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollHeight');
    const origClientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight');
    Object.defineProperty(HTMLElement.prototype, 'scrollHeight', {
      configurable: true,
      get() {
        return this.classList?.contains('bn-help-tip-pop') ? 900 : 100;
      },
    });
    Object.defineProperty(HTMLElement.prototype, 'clientHeight', {
      configurable: true,
      get() {
        return this.classList?.contains('bn-help-tip-pop') ? 320 : 100;
      },
    });
    try {
      render(
        <HelpTip
          label="超长解释"
          text={'第一行说明\n'.repeat(40)}
        />,
      );
      await user.click(screen.getByRole('button', { name: '解释：超长解释' }));
      const pop = screen.getByRole('tooltip');
      expect(pop.style.pointerEvents).toBe('auto');
    } finally {
      if (origScrollHeight) {
        Object.defineProperty(HTMLElement.prototype, 'scrollHeight', origScrollHeight);
      } else {
        delete (HTMLElement.prototype as unknown as Record<string, unknown>).scrollHeight;
      }
      if (origClientHeight) {
        Object.defineProperty(HTMLElement.prototype, 'clientHeight', origClientHeight);
      } else {
        delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientHeight;
      }
    }
  });
});
