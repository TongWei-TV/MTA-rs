window.__ModuleLoader__.load({
  id: '@local/rtw88-p2p-guard',
  factory(require) {
    const React = require('react')
    const h = React.createElement

    const PANEL_ID = 'rtw88-p2p-guard'

    function GuardIcon() {
      return h('svg', {
        viewBox: '0 0 36 36', width: 20, height: 20, 'aria-hidden': true,
        style: { display: 'block' },
      },
        h('path', {
          d: 'M18 3 L29 7.5 V17 C29 24.6 24.4 30.2 18 33 C11.6 30.2 7 24.6 7 17 V7.5 Z',
          fill: 'var(--dsw-alias-accent-fg, #3a7bd5)',
        }),
        h('path', {
          d: 'M11.2 15.4 C14.1 12.7 21.9 12.7 24.8 15.4 M13.7 18.4 C15.6 16.7 20.4 16.7 22.3 18.4',
          fill: 'none', stroke: 'var(--dsw-alias-bg, #fff)', strokeWidth: 2.2, strokeLinecap: 'round',
        }),
        h('circle', { cx: 18, cy: 21.6, r: 2, fill: 'var(--dsw-alias-bg, #fff)' })
      )
    }

    function Row({ label, command, onRun }) {
      return h('div', {
        style: {
          display: 'flex', alignItems: 'center', justifyContent: 'space-between',
          gap: 12, padding: '8px 10px', borderRadius: 8,
          background: 'var(--dsw-alias-bg-subtle, rgba(127,127,127,.08))',
        },
      },
        h('div', {},
          h('div', { style: { fontSize: 13, fontWeight: 600 } }, label),
          h('code', {
            style: {
              fontSize: 12, opacity: .7, display: 'block', marginTop: 2,
              fontFamily: 'ui-monospace, monospace',
            },
          }, command)
        ),
        h('button', {
          type: 'button',
          onClick: onRun,
          style: {
            border: '1px solid var(--dsw-alias-border, rgba(127,127,127,.3))',
            background: 'var(--dsw-alias-bg, transparent)',
            color: 'inherit', borderRadius: 6, padding: '4px 12px',
            cursor: 'pointer', fontSize: 12, whiteSpace: 'nowrap',
          },
        }, '运行')
      )
    }

    function GuardPanel({ onRun }) {
      return h('div', {
        style: { padding: '20px 24px', maxWidth: 760, fontSize: 14, lineHeight: 1.6 },
      },
        h('h2', { style: { margin: '0 0 4px', fontSize: 20 } }, 'RTL8822BE P2P 驱动守卫'),
        h('p', { style: { margin: '0 0 20px', opacity: .7 } },
          '内核升级后检测网卡驱动是否回退到内核 rtw88，并按方法 A 给出 lwfinger 下游驱动的重装步骤。'
        ),
        h('div', { style: { display: 'grid', gap: 8 } },
          h(Row, { label: '查看当前状态', command: '/p2p status', onRun: () => onRun('/p2p status') }),
          h(Row, { label: '保存当前驱动为基线', command: '/p2p baseline', onRun: () => onRun('/p2p baseline') }),
          h(Row, { label: '检测回退并给出重装步骤', command: '/p2p detect', onRun: () => onRun('/p2p detect') })
        ),
        h('p', { style: { marginTop: 20, opacity: .6, fontSize: 12 } },
          '点击“运行”会在新会话中填入对应命令（也可在聊天框直接输入）。检测本身只读，不会改动驱动或系统。'
        )
      )
    }

    return {
      inject: ['slots', 'uiWorkspace'],
      apply(ctx) {
        const run = (prompt) => ctx.uiWorkspace.startSession(void 0, {
          prompt,
          whenDraftExists: 'append',
        })
        ctx.slots.inject('main', () => ctx.slots.register({
          name: 'main', key: PANEL_ID,
          inject: () => ({ onRun: run }),
        }, GuardPanel))
        ctx.slots.inject('sidebar.panellist', () => ctx.slots.register({
          name: 'sidebar.panellist', id: PANEL_ID, order: 20,
          label: 'P2P 驱动守卫',
        }, GuardIcon))
      },
    }
  },
})
