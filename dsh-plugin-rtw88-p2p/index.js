import { execFile } from 'node:child_process'
import { promisify } from 'node:util'

const run = promisify(execFile)

// All host inspection is read-only and goes through monitor.sh.
const MONITOR = new URL('./scripts/monitor.sh', import.meta.url).pathname

function describeTool() {
  return [
    'Inspect the RTL8822BE WiFi driver on this Linux host and determine whether',
    'the lwfinger downstream driver (with Wi-Fi Direct / P2P support) is still',
    'active or has fallen back to the in-kernel rtw88 driver after a system or',
    'kernel upgrade. Use baseline to record the current driver as the reference,',
    'detect to compare against that baseline and get reinstall guidance, and',
    'status for a plain report. Read-only: never changes the driver or system.',
  ].join(' ')
}

function render(_args, value) {
  return [{ type: 'text', text: value }]
}

async function monitor(action) {
  try {
    const { stdout, stderr } = await run('/bin/bash', [MONITOR, action], {
      encoding: 'utf8',
      maxBuffer: 256 * 1024,
      timeout: 20_000,
    })
    return (stdout || '') + (stderr ? `\n[stderr] ${stderr}` : '')
  } catch (err) {
    const detail = (err.stdout || '') + (err.stderr || '') + (err.message || String(err))
    return `monitor.sh failed: ${detail}`
  }
}

export const inject = ['tools', 'commands']

// Shared operation implementation: the agent tool and the user-facing slash
// command both call this, so there is a single source of truth (user-actions.md).
async function runAction(raw) {
  const action = String(raw || '').trim().toLowerCase() || 'status'
  if (!['baseline', 'detect', 'status'].includes(action)) {
    return { kind: 'error', text: `Unknown action "${action}". Use: status | baseline | detect.` }
  }
  const text = await monitor(action)
  return { kind: 'success', text }
}

function commandHelp() {
  return [
    'Wi-Fi Direct driver guard:',
    '  /p2p status    - show current RTL8822BE driver state',
    '  /p2p baseline  - save current driver as the reference',
    '  /p2p detect    - compare with baseline; show reinstall steps on fallback',
  ].join('\n')
}

export function apply(ctx) {
  // Plain tool definition using raw JSON Schema. defineTool() only converts the
  // DSL to JSON Schema and adds validation; supplying JSON Schema directly keeps
  // this workspace-linked bundle independent of DSH-internal module resolution.
  const tool = {
    name: 'rtw88_p2p_guard',
    description: describeTool(),
    parameters: {
      type: 'object',
      additionalProperties: false,
      required: ['action'],
      properties: {
        action: {
          type: 'string',
          enum: ['baseline', 'detect', 'status'],
          description: 'baseline = save the current driver state as the reference; detect = compare with the baseline and show reinstall steps if it changed; status = just report the current state.',
        },
      },
    },
    output: {
      schema: { type: 'string' },
      render,
    },
    async execute(args) {
      const result = await runAction(args.action)
      return result.kind === 'error' ? `Error: ${result.text}` : result.text
    },
  }

  const unregisterTool = ctx.tools.register(tool)

  // User-facing interface in the Web client's command palette. Running
  // `/p2p ...` goes straight to this handler and renders the result in the UI,
  // with no model message and no LLM round-trip.
  const unregisterCommand = ctx.commands?.register({
    name: 'p2p',
    description: 'RTL8822BE Wi-Fi Direct driver guard: status, baseline, detect',
    input: { hint: '<status|baseline|detect>' },
    handler: ({ rawInput }) => {
      const arg = String(rawInput || '').trim()
      if (!arg || arg === 'help') return { kind: 'success', text: commandHelp() }
      return runAction(arg)
    },
  })

  ctx.effect(() => () => {
    unregisterTool()
    unregisterCommand?.()
  })
}

export const name = 'rtw88-p2p-guard'
