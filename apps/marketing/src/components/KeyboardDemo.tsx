import { useEffect, useReducer, useRef, useState, type KeyboardEvent } from 'react'
import {
  Archive,
  ArrowLeft,
  ChevronDown,
  ChevronUp,
  Mail,
  Inbox,
  Star,
  Trash2,
} from '@inlark/ui/icons'
import { accountById, inbox, type Conversation } from '../data/mail'
import { AccountMark, MailRow, SenderTile } from './mail/MailRow'

type Command =
  'next' | 'previous' | 'open' | 'close' | 'archive' | 'trash' | 'star' | 'unread' | 'undo'

interface Snapshot {
  items: Conversation[]
  focus: number
  open: boolean
}

interface State extends Snapshot {
  history: Snapshot[]
  toast?: { id: number; text: string; undoable: boolean }
}

const start: State = {
  items: inbox.slice(0, 7).map((c) => ({ ...c })),
  focus: 0,
  open: false,
  history: [],
}

const clamp = (value: number, length: number) => Math.max(0, Math.min(value, length - 1))
const snapshot = ({ items, focus, open }: State): Snapshot => ({ items, focus, open })
const say = (state: State, text: string, undoable = true) => ({
  id: (state.toast?.id ?? 0) + 1,
  text,
  undoable,
})

const markRead = (items: Conversation[], index: number) =>
  items.map((c, i) => (i === index && c.unread ? { ...c, unread: false } : c))

type Action = Command | 'reset' | { select: string; open: boolean }

function reduce(state: State, command: Action): State {
  if (typeof command === 'object') {
    const focus = state.items.findIndex((item) => item.id === command.select)
    if (focus < 0 || (focus === state.focus && !command.open)) return state
    return {
      ...state,
      focus,
      open: command.open,
      items: command.open ? markRead(state.items, focus) : state.items,
    }
  }
  if (command === 'reset') return { ...start, toast: say(state, 'Demo inbox restored', false) }
  if (command === 'undo') {
    const previous = state.history.at(-1)
    if (!previous) return { ...state, toast: say(state, 'Nothing to undo', false) }
    return { ...previous, history: state.history.slice(0, -1), toast: say(state, 'Undone', false) }
  }
  const current = state.items[state.focus]
  if (!current) return state
  const saved = [...state.history, snapshot(state)].slice(-20)
  switch (command) {
    case 'next':
    case 'previous': {
      const focus = clamp(state.focus + (command === 'next' ? 1 : -1), state.items.length)
      return { ...state, focus, items: state.open ? markRead(state.items, focus) : state.items }
    }
    case 'open':
      return { ...state, open: true, items: markRead(state.items, state.focus) }
    case 'close':
      return { ...state, open: false }
    case 'archive':
    case 'trash': {
      const items = state.items.filter((_, i) => i !== state.focus)
      const focus = clamp(state.focus, items.length)
      return {
        items: state.open && items.length ? markRead(items, focus) : items,
        focus,
        open: state.open && items.length > 0,
        history: saved,
        toast: say(state, command === 'archive' ? 'Archived' : 'Moved to trash'),
      }
    }
    case 'star': {
      const items = state.items.map((c, i) =>
        i === state.focus ? { ...c, starred: !c.starred } : c,
      )
      return {
        ...state,
        items,
        history: saved,
        toast: say(state, current.starred ? 'Unstarred' : 'Starred'),
      }
    }
    case 'unread': {
      const items = state.items.map((c, i) => (i === state.focus ? { ...c, unread: true } : c))
      return { ...state, items, open: false, history: saved, toast: say(state, 'Marked as unread') }
    }
  }
}

const keymap: Record<string, Command> = {
  j: 'next',
  k: 'previous',
  o: 'open',
  enter: 'open',
  escape: 'close',
  e: 'archive',
  '#': 'trash',
  s: 'star',
  u: 'unread',
  z: 'undo',
}

const legend: {
  title: string
  keys: { command: Command; key: string; label: string; short: string }[]
}[] = [
  {
    title: 'Move',
    keys: [
      { command: 'next', key: 'J', label: 'Next conversation', short: 'Next' },
      { command: 'previous', key: 'K', label: 'Previous conversation', short: 'Previous' },
      { command: 'open', key: '↵', label: 'Open', short: 'Open' },
      { command: 'close', key: 'Esc', label: 'Back to the list', short: 'Back' },
    ],
  },
  {
    title: 'Triage',
    keys: [
      { command: 'archive', key: 'E', label: 'Archive', short: 'Archive' },
      { command: 'trash', key: '#', label: 'Move to trash', short: 'Trash' },
      { command: 'star', key: 'S', label: 'Star or unstar', short: 'Star' },
      { command: 'unread', key: 'U', label: 'Mark as unread', short: 'Unread' },
      { command: 'undo', key: 'Z', label: 'Undo', short: 'Undo' },
    ],
  },
]

export function KeyboardDemo() {
  const [state, dispatch] = useReducer(reduce, start)
  const [pressed, setPressed] = useState<Command>()
  const [leaving, setLeaving] = useState<string>()
  const listRef = useRef<HTMLDivElement>(null)
  const latest = useRef(state)
  latest.current = state
  const pending = useRef<{ timer: number; command: Command }>(undefined)

  // A row being archived finishes leaving before the next key applies, so fast typing is never lost.
  const settle = () => {
    if (!pending.current) return
    window.clearTimeout(pending.current.timer)
    dispatch(pending.current.command)
    pending.current = undefined
    setLeaving(undefined)
  }

  const run = (command: Command) => {
    setPressed(command)
    window.setTimeout(() => setPressed((p) => (p === command ? undefined : p)), 180)
    const wasPending = !!pending.current
    settle()
    const current = latest.current.items[latest.current.focus]
    // Let the row slide away before the list closes the gap.
    if (
      (command === 'archive' || command === 'trash') &&
      current &&
      !latest.current.open &&
      !wasPending
    ) {
      setLeaving(current.id)
      pending.current = { command, timer: window.setTimeout(settle, 190) }
      return
    }
    dispatch(command)
  }

  const onKey = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return
    const key = event.key.toLowerCase()
    const command = keymap[key]
    if (
      !command ||
      (key === 'enter' && event.target instanceof Element && event.target.closest('button'))
    )
      return
    event.preventDefault()
    run(command)
    listRef.current?.focus({ preventScroll: true })
  }

  const current = state.items[state.focus]
  return (
    <div
      className="demo-layout"
      id="keyboard"
      tabIndex={-1}
      role="group"
      aria-labelledby="demo-heading"
      onKeyDown={onKey}
    >
      <div className="demo-controls">
        <p className="demo-label">
          <i aria-hidden="true" />
          Interactive demo
        </p>
        <h2 id="demo-heading">Inside the inbox.</h2>
        <p className="demo-instructions">
          Open a message, archive it, or bring it back. Click the keys to try a shortcut.
        </p>
      </div>
      <div className="demo-window">
        <div className="demo-chrome" aria-hidden="true">
          <i />
          <i />
          <i />
          <span>inlark</span>
        </div>
        <div className="demo-frame @container">
          <div className="app h-full">
            <div
              ref={listRef}
              tabIndex={0}
              role="group"
              aria-roledescription="Interactive inbox demo"
              aria-label="Demo inbox. Press J and K to move, Enter to open, E to archive, S to star, Z to undo."
              className="app-main relative h-full outline-none"
            >
              {state.open && current ? (
                <Reader
                  conversation={current}
                  position={state.focus + 1}
                  total={state.items.length}
                  onCommand={(command) => {
                    run(command)
                    listRef.current?.focus({ preventScroll: true })
                  }}
                />
              ) : (
                <List
                  items={state.items}
                  focus={state.focus}
                  leaving={leaving}
                  onSelect={(id, open) => {
                    settle()
                    dispatch({ select: id, open })
                    if (open) listRef.current?.focus({ preventScroll: true })
                  }}
                  onReset={() => dispatch('reset')}
                />
              )}
              <Toast
                toast={state.toast}
                canUndo={state.history.length > 0}
                onUndo={() => run('undo')}
              />
            </div>
          </div>
        </div>
      </div>
      <div className="demo-shortcuts">
        {legend.map((group) => (
          <div className="shortcut-group" key={group.title}>
            <p>{group.title}</p>
            <ul>
              {group.keys.map((item) => (
                <li key={item.command}>
                  <button
                    type="button"
                    onClick={() => run(item.command)}
                    aria-label={item.label}
                    className={'shortcut' + (pressed === item.command ? ' is-pressed' : '')}
                  >
                    <kbd>{item.key}</kbd>
                    <span>{item.short}</span>
                  </button>
                </li>
              ))}
            </ul>
          </div>
        ))}
      </div>
    </div>
  )
}

function List({
  items,
  focus,
  leaving,
  onSelect,
  onReset,
}: {
  items: Conversation[]
  focus: number
  leaving?: string
  onSelect: (id: string, open: boolean) => void
  onReset: () => void
}) {
  const selected = useRef<HTMLButtonElement>(null)
  const selectedId = items[focus]?.id
  useEffect(() => {
    const row = selected.current
    const scroller = row?.parentElement
    if (!row || !scroller) return
    const box = row.getBoundingClientRect()
    const viewport = scroller.getBoundingClientRect()
    if (box.bottom > viewport.bottom) scroller.scrollTop += box.bottom - viewport.bottom
    else if (box.top < viewport.top) scroller.scrollTop += box.top - viewport.top
  }, [selectedId])
  const unread = items.filter((c) => c.unread).length
  return (
    <div className="flex h-full flex-col">
      <header className="inbox-head flex items-center gap-2.5 border-b border-(--border) px-5 py-3.5">
        <Inbox size={18} className="text-(--accent)" />
        <h3 className="text-[17px] font-semibold text-(--text-strong)">Unified inbox</h3>
        <span className="rounded-[5px] border border-(--border-strong) px-1.5 text-[10.5px] text-(--muted)">
          {unread ? unread + ' unread' : 'All read'}
        </span>
        <span className="head-accounts ml-auto text-[11px] text-(--muted)">All accounts</span>
      </header>
      {items.length ? (
        <div className="min-h-0 flex-1 overflow-y-auto">
          {items.map((c, i) => (
            <button
              type="button"
              key={c.id}
              ref={i === focus ? selected : undefined}
              className={
                'demo-row block w-full text-left' + (leaving === c.id ? ' is-leaving' : '')
              }
              aria-current={i === focus ? true : undefined}
              onFocus={() => onSelect(c.id, false)}
              onClick={() => onSelect(c.id, true)}
            >
              <MailRow conversation={c} focused={i === focus} />
            </button>
          ))}
        </div>
      ) : (
        <div className="grid flex-1 place-items-center text-center">
          <div>
            <div className="mx-auto mb-4 grid size-11 place-items-center rounded-full bg-(--surface) text-(--accent)">
              <Mail size={20} />
            </div>
            <p className="text-[15px] font-medium text-(--text-strong)">You’re all caught up</p>
            <p className="mt-1 text-[12px] text-(--muted)">
              Press <span className="app-kbd">Z</span> to undo, or{' '}
              <button type="button" onClick={onReset} className="text-(--accent) hover:underline">
                refill the inbox
              </button>
              .
            </p>
          </div>
        </div>
      )}
    </div>
  )
}

function Reader({
  conversation: c,
  position,
  total,
  onCommand,
}: {
  conversation: Conversation
  position: number
  total: number
  onCommand: (command: Command) => void
}) {
  const account = accountById[c.account]
  return (
    <div className="flex h-full flex-col">
      <header className="reader-toolbar flex items-center gap-4 border-b border-(--border) px-4 py-2.5 text-(--muted)">
        <button
          type="button"
          onClick={() => onCommand('close')}
          className="flex items-center gap-1.5 text-[12px] text-(--secondary)"
        >
          <ArrowLeft size={14} /> Inbox
        </button>
        <span className="h-4 w-px bg-(--border-strong)" />
        <button type="button" aria-label="Archive message" onClick={() => onCommand('archive')}>
          <Archive size={15} />
        </button>
        <button type="button" aria-label="Trash message" onClick={() => onCommand('trash')}>
          <Trash2 size={15} />
        </button>
        <button
          type="button"
          aria-label="Star message"
          aria-pressed={!!c.starred}
          onClick={() => onCommand('star')}
        >
          <Star
            size={15}
            className={c.starred ? 'text-(--star)' : ''}
            fill={c.starred ? 'currentColor' : 'none'}
          />
        </button>
        <span className="ml-auto flex items-center gap-2 text-[11px] whitespace-nowrap">
          {position} of {total}
          <button
            type="button"
            aria-label="Previous message"
            disabled={position === 1}
            onClick={() => onCommand('previous')}
          >
            <ChevronUp size={14} />
          </button>
          <button
            type="button"
            aria-label="Next message"
            disabled={position === total}
            onClick={() => onCommand('next')}
          >
            <ChevronDown size={14} />
          </button>
        </span>
      </header>
      <article className="demo-reader min-h-0 flex-1 overflow-y-auto px-5 py-5">
        <div className="flex items-center gap-2 text-[11px] text-(--muted)">
          <AccountMark account={account} size={13} /> {account.name}
          <span className="text-(--faint)">·</span> Conversation
        </div>
        <h3 className="mt-2 text-[20px] font-semibold tracking-[-0.01em] text-(--text-strong)">
          {c.subject}
        </h3>
        <div className="mt-5 flex items-center gap-3 border-t border-(--border) pt-5">
          <SenderTile name={c.sender} tint={c.tint} />
          <div className="text-[12.5px]">
            <span className="font-medium text-(--text-strong)">{c.sender}</span>
            <span className="ml-2 text-(--muted)">to {account.email}</span>
          </div>
          <span className="ml-auto text-[11px] text-(--muted)">Today · {c.time}</span>
        </div>
        <div className="mt-4 flex flex-col gap-3 pl-[34px] text-[13px] leading-[1.65] whitespace-pre-line text-(--text)">
          {(c.body ?? [c.preview]).map((p, i) => (
            <p key={i}>{p}</p>
          ))}
        </div>
      </article>
    </div>
  )
}

function Toast({
  toast,
  canUndo,
  onUndo,
}: {
  toast?: State['toast']
  canUndo: boolean
  onUndo: () => void
}) {
  const [hidden, setHidden] = useState<number>()
  useEffect(() => {
    if (!toast) return
    const timer = window.setTimeout(() => setHidden(toast.id), 4000)
    return () => window.clearTimeout(timer)
  }, [toast])
  return (
    <div
      className="pointer-events-none absolute inset-x-0 bottom-4 flex justify-center"
      role="status"
    >
      {toast && hidden !== toast.id && (
        <div
          key={toast.id}
          className="demo-toast pointer-events-auto flex items-center gap-3 rounded-[9px] border border-(--border-strong) bg-(--raised) py-2 pr-2 pl-3.5 text-[12px] text-(--text-strong) shadow-[0_18px_50px_var(--shadow)]"
        >
          {toast.text}
          {toast.undoable && canUndo && (
            <button
              type="button"
              onClick={onUndo}
              className="flex items-center gap-1.5 rounded-md px-2 py-1 text-(--accent) hover:bg-(--hover)"
            >
              Undo <span className="app-kbd">Z</span>
            </button>
          )}
        </div>
      )}
    </div>
  )
}
