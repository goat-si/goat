// Adapted from v1 subagentDisplay.ts and subagentRuntime.ts (916b5ccc1b2).
function formatSubagentDisplayTitle(title: string): string {
  const displayTitle = title.replace(/^Subagent:\s*/i, '')
  const path = /^\/root\/(?:[^/]+\/)*([^/]+)\/?$/u.exec(displayTitle)
  if (!path) return displayTitle
  const name = (path[1] ?? "").replace(/[_\s]+/gu, ' ').trim()
  return name.replace(/(^|\s)\S/gu, letter => letter.toUpperCase()) || displayTitle
}

import { goatBotPreviewText, previewPrefix } from "@goat2/client/goat-bot-preview-text";
import type { AgentEntry } from './model'

const nicknames = ['Galileo', 'Kepler', 'Noether', 'Hopper', 'Curie', 'Turing', 'Lovelace', 'Faraday']

export function agentName(agent: AgentEntry, _index: number): string {
  const title = agent.title?.trim() ?? ''
  if (title && title !== agent.task?.trim() && !/^\[|\n/u.test(title) && title.length <= 60) return formatSubagentDisplayTitle(title)
  const hash = [...agent.key].reduce((value, char) => (value * 31 + char.charCodeAt(0)) >>> 0, 0)
  return nicknames[hash % nicknames.length] ?? nicknames[0] ?? "Galileo"
}

export function agentTask(task: string | null): string {
  let text = previewPrefix(task ?? '').trim()
  const tag = /^(?:\s*\[[A-Z0-9_-]+\][^\n]*\n?)+/u.exec(text)
  if (tag) {
    const rest = text.slice(tag[0].length).trim()
    if (rest) text = rest
    else text = text.replace(/^\s*\[[A-Z0-9_-]+\]\s*/u, '')
  }
  text = goatBotPreviewText(text)
  if (text.length <= 80) return text
  let end = 77
  const previous = text.charCodeAt(end - 1), next = text.charCodeAt(end)
  if (previous >= 0xd800 && previous <= 0xdbff && next >= 0xdc00 && next <= 0xdfff) end -= 1
  return `${text.slice(0, end)}...`
}
