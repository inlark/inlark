import { cn } from '@inlark/ui'
import { useId, useRef, useState, type ReactNode } from 'react'
import { Lock, LockOpen, X } from '@inlark/ui/icons'
import { isValidRecipientEmail as valid, parseAddresses, type Address } from '@inlark/core'
import { Avatar } from '@inlark/ui'

const same = (a: Address, b: Address) => a.email.toLowerCase() === b.email.toLowerCase()
const format = (a: Address) => (a.name ? a.name + ' <' + a.email + '>' : a.email)
/** Whether mail to a recipient can be encrypted, shown on their chip while encrypting. */
export interface ChipSecurity {
  ready: boolean
  label: string
}

/** From, recipients and subject share one label column and the same focus treatment. */
export const composeField = cn(
  'compose-field flex min-h-11 items-center gap-3 border-b border-border transition-colors',
  '[&>label]:w-12 [&>label]:shrink-0 [&>label]:text-muted focus-within:[&>label]:text-primary',
  'focus-within:border-primary [&_input]:border-0 [&_input]:bg-transparent [&_input]:px-0 [&_input:focus-visible]:outline-none',
)

/**
 * Recipients as removable chips with keyboard autocomplete. Text that has been typed but not yet
 * committed is still reported, so autosave and sending never lose an address.
 */
export function RecipientField({
  id,
  label,
  defaultValue,
  suggestions,
  disabled,
  autoFocus,
  placeholder,
  onChange,
  security,
  children,
}: {
  id: string
  label: string
  defaultValue: Address[]
  suggestions: Address[]
  disabled?: boolean
  autoFocus?: boolean
  placeholder?: string
  onChange: (addresses: Address[]) => void
  security?: (address: Address) => ChipSecurity | undefined
  children?: ReactNode
}) {
  const [chips, setChips] = useState(defaultValue)
  const [text, setText] = useState('')
  const [open, setOpen] = useState(false)
  const [active, setActive] = useState(0)
  const input = useRef<HTMLInputElement>(null)
  const listId = useId()
  const set = (nextChips: Address[], nextText: string) => {
    setChips(nextChips)
    setText(nextText)
    onChange([...nextChips, ...parseAddresses(nextText)])
  }
  const add = (addresses: Address[]) => {
    const next = [...chips]
    for (const address of addresses) if (!next.some((c) => same(c, address))) next.push(address)
    set(next, '')
    setOpen(false)
  }
  const commit = () => {
    const parsed = parseAddresses(text)
    if (parsed.length) add(parsed)
    return parsed.length > 0
  }
  const query = text.trim().toLowerCase()
  const matches = query
    ? suggestions
        .filter(
          (a) =>
            !chips.some((c) => same(c, a)) &&
            ((a.name || '')
              .toLowerCase()
              .split(/\s+/)
              .some((word) => word.startsWith(query)) ||
              a.email.toLowerCase().startsWith(query) ||
              (query.length > 2 && (a.name + ' ' + a.email).toLowerCase().includes(query))),
        )
        .slice(0, 6)
    : []
  const showing = open && matches.length > 0
  const highlighted = Math.min(active, matches.length - 1)
  return (
    <div
      className={cn(composeField, 'recipient-field relative cursor-text py-1.5')}
      onClick={() => input.current?.focus()}
    >
      <label htmlFor={id}>{label}</label>
      <div className="recipient-chips flex min-w-0 flex-1 flex-wrap items-center gap-1.25">
        {chips.map((chip, i) => {
          const secure = valid(chip.email) ? security?.(chip) : undefined
          return (
            <span
              key={chip.email + i}
              className={cn(
                'recipient-chip inline-flex h-6.5 max-w-[min(100%,320px)] items-center gap-1 rounded-lg border border-border-strong',
                'bg-field pl-2 pr-1 text-[12px] text-foreground cursor-default light:bg-hover [&>svg]:shrink-0',
                (!valid(chip.email) || (secure && !secure.ready)) &&
                  'invalid border-danger/45 bg-danger/8 text-danger light:bg-danger/8',
                disabled && 'pr-2',
              )}
              title={
                valid(chip.email)
                  ? chip.email + (secure ? ' · ' + secure.label : '')
                  : chip.email + ' is not a valid address'
              }
              onDoubleClick={() => {
                if (disabled) return
                set(
                  chips.filter((_, index) => index !== i),
                  format(chip),
                )
                input.current?.focus()
              }}
            >
              {secure &&
                (secure.ready ? (
                  <Lock size={11} className="text-primary" aria-label={secure.label} />
                ) : (
                  <LockOpen size={11} aria-label={secure.label} />
                ))}
              <span className="truncate">{chip.name || chip.email}</span>
              {!disabled && (
                <button
                  type="button"
                  tabIndex={-1}
                  className="grid size-4.5 shrink-0 place-items-center rounded text-muted hover:bg-border-strong hover:text-strong"
                  aria-label={'Remove ' + (chip.name || chip.email)}
                  onClick={(event) => {
                    event.stopPropagation()
                    set(
                      chips.filter((_, index) => index !== i),
                      text,
                    )
                  }}
                >
                  <X size={12} />
                </button>
              )}
            </span>
          )
        })}
        <input
          className="min-w-30 flex-1 py-1.25 text-[13px]"
          ref={input}
          id={id}
          disabled={disabled}
          autoFocus={autoFocus}
          autoComplete="off"
          spellCheck={false}
          placeholder={chips.length ? '' : placeholder}
          value={text}
          role="combobox"
          aria-expanded={showing}
          aria-controls={listId}
          aria-autocomplete="list"
          aria-activedescendant={showing ? listId + '-' + highlighted : undefined}
          onChange={(event) => {
            set(chips, event.target.value)
            setOpen(true)
            setActive(0)
          }}
          onBlur={() => {
            commit()
            setOpen(false)
          }}
          onPaste={(event) => {
            const pasted = event.clipboardData.getData('text')
            if (/[,;\n]/.test(pasted)) {
              event.preventDefault()
              add(parseAddresses(text + pasted.replace(/\n/g, ',')))
            }
          }}
          onKeyDown={(event) => {
            if (event.ctrlKey || event.metaKey || event.altKey) return
            if (showing && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
              event.preventDefault()
              const step = event.key === 'ArrowDown' ? 1 : -1
              setActive((highlighted + step + matches.length) % matches.length)
            } else if ((event.key === 'Enter' || event.key === 'Tab') && showing) {
              event.preventDefault()
              add([matches[highlighted]])
            } else if (event.key === 'Enter' || event.key === ',' || event.key === ';') {
              if (text.trim()) {
                event.preventDefault()
                commit()
              }
            } else if (event.key === 'Tab' && text.trim()) {
              commit()
            } else if (event.key === 'Backspace' && !text && chips.length) {
              event.preventDefault()
              const last = chips[chips.length - 1]
              set(chips.slice(0, -1), format(last))
            } else if (event.key === 'Escape' && showing) {
              event.stopPropagation()
              event.preventDefault()
              setOpen(false)
            }
          }}
        />
      </div>
      {children}
      {showing && (
        <div
          className={cn(
            'recipient-suggestions [&_button]:flex [&_button]:items-center [&_button]:gap-2.5 [&_button]:w-full',
            '[&_button]:py-1.5 [&_button]:px-2 [&_button]:text-left [&_button]:border-0 [&_button]:rounded-sm',
            '[&_button]:bg-none [&_button]:bg-transparent [&_button.active]:bg-selected [&_span:not(.avatar)]:min-w-0',
            '[&_strong]:block [&_strong]:overflow-hidden [&_strong]:text-ellipsis [&_strong]:whitespace-nowrap',
            '[&_small]:block [&_small]:overflow-hidden [&_small]:text-ellipsis [&_small]:whitespace-nowrap',
            '[&_strong]:text-[13px] [&_strong]:font-medium [&_small]:text-[12px] [&_small]:text-muted absolute z-5',
            'top-[calc(100%+4px)] left-13 w-[min(360px,_calc(100%_-_52px))] p-1 bg-raised border border-solid',
            'border-border-strong rounded-lg shadow-popup',
          )}
          role="listbox"
          id={listId}
        >
          {matches.map((match, i) => (
            <button
              type="button"
              key={match.email}
              id={listId + '-' + i}
              role="option"
              aria-selected={i === highlighted}
              className={cn(i === highlighted && 'active')}
              tabIndex={-1}
              onMouseDown={(event) => event.preventDefault()}
              onMouseMove={() => setActive(i)}
              onClick={() => {
                add([match])
                input.current?.focus()
              }}
            >
              <Avatar name={match.name || match.email} size={28} />
              <span>
                <strong>{match.name || match.email}</strong>
                {match.name && <small>{match.email}</small>}
              </span>
            </button>
          ))}
        </div>
      )}
    </div>
  )
}
