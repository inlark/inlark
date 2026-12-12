import { cn } from '@inlark/ui'
import { Fragment, useEffect, useId, useRef, useState } from 'react'
import { ArrowDown, ArrowUp, Check, CornerDownLeft, Inbox, Search } from '@inlark/ui/icons'
import { Modal } from '@inlark/ui'
import { Wordmark } from '@inlark/ui/components/wordmark'
import type { Account } from '@inlark/core'
import { AccountMark } from './AccountMark'

export interface Command {
  id: string
  label: string
  group: string
  icon: typeof Inbox
  key?: string
  /** Extra words that should find this command, e.g. “dark” for the theme. */
  keywords?: string
  /** Marks the current choice among alternatives such as themes. */
  checked?: boolean
  /** Shown in place of the icon for account commands. */
  account?: Account
  /** A short explanation below the label, e.g. why the command is unavailable. */
  description?: string
  /** Shown dimmed; running it should explain why rather than act. */
  disabled?: boolean
  run: () => void
}

/**
 * Every typed word must start a word in the label or keywords (or appear inside one, for
 * longer words). Label matches outrank keyword matches, and earlier matches rank higher.
 */
export function rank(command: Pick<Command, 'label' | 'keywords'>, query: string): number {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean)
  if (!words.length) return 1
  const label = command.label.toLowerCase()
  const extra = (command.keywords || '').toLowerCase()
  let score = 0
  for (const word of words) {
    const starts = (text: string) => {
      const at = text.search(
        new RegExp('(^|[\\s/·“-])' + word.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')),
      )
      return at < 0 ? -1 : at
    }
    const inLabel = starts(label)
    if (inLabel >= 0) score += 100 - Math.min(inLabel, 60)
    else if (starts(extra) >= 0) score += 30
    else if (word.length >= 3 && (label.includes(word) || extra.includes(word))) score += 10
    else return 0
  }
  return score + (label.startsWith(words[0]) ? 50 : 0)
}

export function CommandPalette({
  open,
  onClose,
  onSearch,
  commands,
}: {
  open: boolean
  onClose: () => void
  onSearch: (text: string) => void
  commands: Command[]
}) {
  const [value, setValue] = useState(''),
    [index, setIndex] = useState(0)
  const listId = useId()
  const results = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (open) {
      setValue('')
      setIndex(0)
    }
  }, [open])
  const query = value.trim()
  const matched = query
    ? commands
        .map((command, order) => ({ command, order, score: rank(command, query) }))
        .filter((entry) => entry.score > 0)
        .sort((a, b) => b.score - a.score || a.order - b.order)
        .map((entry) => entry.command)
    : commands
  const options: Command[] = [
    ...matched,
    ...(query
      ? [
          {
            id: 'search',
            group: 'Mail',
            label: 'Search all mail for “' + query + '”',
            icon: Search,
            key: '↵',
            run: () => onSearch(query),
          },
        ]
      : []),
  ]
  const activeIndex = Math.max(0, Math.min(index, options.length - 1))
  useEffect(() => {
    results.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' })
  }, [activeIndex, query])
  const run = (i: number) => {
    if (!options[i]) return
    onClose()
    options[i].run()
  }
  return (
    <Modal
      open={open}
      onOpenChange={(open) => {
        if (!open) onClose()
      }}
      title="Search & commands"
      className={cn(
        'command-modal p-0 w-152.5 [&>.modal-heading]:sr-only [&>.modal-heading_.button]:hidden',
        '[&_kbd]:h-5 [&_kbd]:min-w-5 [&_kbd]:bg-background [&_kbd]:text-secondary [&_kbd]:text-[11px]',
        'top-[min(16vh,_140px)] transform-[translate(-50%,_0)]',
        'data-starting-style:transform-[translate(-50%,_-6px)_scale(0.985)]',
        'data-ending-style:transform-[translate(-50%,_-6px)_scale(0.985)]',
      )}
    >
      <div className="command-input flex h-15 items-center gap-3 border-b border-border-strong pl-5 pr-4 text-muted has-[:focus-visible]:text-primary">
        <Search size={19} className="shrink-0" aria-hidden />
        <input
          className="min-w-0 flex-1 border-0 bg-transparent px-0 text-[15px] text-strong caret-primary focus-visible:outline-none"
          autoFocus
          placeholder="Type a command or search your mail…"
          value={value}
          aria-label="Search commands or mail"
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={open}
          aria-controls={listId}
          aria-activedescendant={options.length ? listId + '-' + activeIndex : undefined}
          onChange={(e) => {
            setValue(e.target.value)
            setIndex(0)
          }}
          onKeyDown={(e) => {
            const step =
              e.key === 'ArrowDown' || (e.ctrlKey && e.key === 'n')
                ? 1
                : e.key === 'ArrowUp' || (e.ctrlKey && e.key === 'p')
                  ? -1
                  : 0
            if (step) {
              e.preventDefault()
              setIndex(options.length ? (activeIndex + step + options.length) % options.length : 0)
            }
            if (e.key === 'Home' && !value) setIndex(0)
            if (e.key === 'End' && !value) setIndex(options.length - 1)
            if (e.key === 'Enter') {
              e.preventDefault()
              run(activeIndex)
            }
          }}
        />
        <button
          className="command-dismiss grid min-h-8 min-w-8 place-items-center rounded-md px-1 hover:bg-hover focus-visible:outline-offset-0"
          onClick={onClose}
          aria-label="Close search"
        >
          <kbd>Esc</kbd>
        </button>
      </div>
      <div
        className="command-results max-h-[min(430px,_calc(100vh_-_260px))] overflow-y-auto scroll-py-2 p-2"
        id={listId}
        role="listbox"
        aria-label="Commands and mail search"
        ref={results}
      >
        {options.map((c, i) => (
          <Fragment key={c.id}>
            {(query ? i === 0 && c.id !== 'search' : options[i - 1]?.group !== c.group) && (
              <div
                className="command-label px-3 pt-3 pb-1.5 text-[11px] font-medium text-muted first:pt-1.5"
                role="presentation"
              >
                {query ? 'Best matches' : c.group}
              </div>
            )}
            {query && c.id === 'search' && i > 0 && (
              <div
                className="command-label px-3 pt-3 pb-1.5 text-[11px] font-medium text-muted"
                role="presentation"
              >
                Mail
              </div>
            )}
            <button
              id={listId + '-' + i}
              role="option"
              aria-selected={activeIndex === i}
              aria-disabled={c.disabled || undefined}
              tabIndex={-1}
              className={cn(
                'relative flex min-h-9.5 w-full items-center gap-2.75 rounded-[7px] px-3 py-1.75 text-left text-[13px]',
                activeIndex === i
                  ? 'active bg-primary/12 text-strong before:absolute before:left-1 before:h-4 before:w-0.5 before:rounded-full before:bg-primary'
                  : 'text-foreground hover:bg-hover hover:text-strong',
                c.disabled && 'unavailable text-muted [&_.command-keys]:opacity-60',
              )}
              onMouseMove={() => activeIndex !== i && setIndex(i)}
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => run(i)}
            >
              <span
                className={cn(
                  'command-icon grid size-5 shrink-0 place-items-center',
                  activeIndex === i && !c.disabled ? 'text-primary' : 'text-muted',
                )}
                aria-hidden
              >
                {c.account ? <AccountMark account={c.account} size={20} /> : <c.icon size={17} />}
              </span>
              <span className="command-text min-w-0 flex-1 [overflow-wrap:anywhere]">
                <span
                  className={cn('line-clamp-2', activeIndex === i && 'font-medium')}
                  title={c.label}
                >
                  {c.label}
                </span>
                {c.account && c.account.email !== c.label && (
                  <small className="block text-[12px] text-muted">{c.account.email}</small>
                )}
                {c.description && (
                  <small className="command-description mt-0.5 block text-[12px] text-secondary">
                    {c.description}
                  </small>
                )}
              </span>
              {query && c.id !== 'search' && (
                <span className="command-group shrink-0 text-[11px] text-muted">{c.group}</span>
              )}
              {c.checked && (
                <Check
                  size={15}
                  className="command-check text-primary"
                  aria-label="Current"
                  role="img"
                />
              )}
              {c.key && (
                <span className="command-keys flex max-w-[42%] flex-wrap justify-end gap-[3px]">
                  {c.key.split(' ').map((k, index) => (
                    <kbd key={index}>{k}</kbd>
                  ))}
                </span>
              )}
            </button>
          </Fragment>
        ))}
        {!options.length && (
          <div className="command-empty py-5.5 px-3 text-center text-[12px] text-muted">
            No commands
          </div>
        )}
      </div>
      <div className="command-footer flex items-center gap-4 border-t border-border-strong bg-background/60 px-5 py-2.75 text-[12px] text-muted">
        <span className="flex items-center gap-1">
          <kbd>
            <ArrowUp size={12} />
          </kbd>
          <kbd className="mr-1">
            <ArrowDown size={12} />
          </kbd>
          Navigate
        </span>
        <span className="command-enter flex items-center gap-2">
          <kbd>
            <CornerDownLeft size={12} />
          </kbd>
          Run
        </span>
        <Wordmark className="command-footer-brand ml-auto text-faint" height={12} />
      </div>
    </Modal>
  )
}
