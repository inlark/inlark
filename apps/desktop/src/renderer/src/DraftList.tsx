import { cn } from '@inlark/ui'
import { FileText, Trash2, X } from '@inlark/ui/icons'
import { Checkbox, IconButton } from '@inlark/ui'
import type { Account, Draft, HeldSend, Message } from '@inlark/core'
import { shortDate } from './mail-date'
import { AccountMark } from './AccountMark'
import { useShortcutText } from './shortcuts'
import { Countdown } from './Toasts'

export type DraftItem =
  { kind: 'local'; key: string; draft: Draft } | { kind: 'server'; key: string; message: Message }

/**
 * A send whose delivery is unconfirmed must be resolved before its draft can go, and a message
 * waiting to be sent is undone from its notification instead.
 */
export const deletable = (item: DraftItem) =>
  item.kind === 'server' || !['uncertain', 'sending'].includes(item.draft.status)

const sendingLabel = (send?: HeldSend) =>
  send ? (
    <>
      Sending in <Countdown to={send.sendAt} className="text-inherit" />
    </>
  ) : (
    'Sending…'
  )

export function DraftRows({
  items,
  held,
  accounts,
  selected,
  onOpen,
  onSelect,
  onDelete,
}: {
  items: DraftItem[]
  /** Messages waiting out their undo window. */
  held: HeldSend[]
  accounts: Account[]
  selected: ReadonlySet<string>
  onOpen: (item: DraftItem) => void
  onSelect: (key: string, range: boolean) => void
  onDelete: (keys: string[]) => void
}) {
  const keys = useShortcutText()
  return (
    <div
      className={cn(
        'draft-rows [&:has(.selected)]:pb-22',
        '[&.selecting_.draft-selector:not(:has([data-disabled]))_.checkbox]:opacity-100',
        '[&.selecting_.draft-selector:not(:has([data-disabled]))>svg]:opacity-0',
        selected.size && 'selecting',
      )}
    >
      {items.map((item) => {
        const subject =
          item.kind === 'server'
            ? item.message.subject || '(No subject)'
            : item.draft.subject || 'New message'
        const accountId = item.kind === 'server' ? item.message.accountId : item.draft.accountId
        const account = accounts.find((a) => a.id === accountId)
        const subtitle =
          item.kind === 'server'
            ? account?.email
            : item.draft.to.map((a) => a.email).join(', ') || 'No recipients yet'
        const date = item.kind === 'server' ? item.message.receivedAt : item.draft.updatedAt
        const canDelete = deletable(item)
        return (
          <div
            className={cn(
              'draft-row flex items-center gap-4 border-b border-border px-(--mail-gutter) text-secondary @max-[900px]/mail:gap-3',
              'hover:bg-hover focus-within:bg-hover [&.selected]:bg-selected',
              '[&:hover_.draft-selector:not(:has([data-disabled]))_.checkbox]:opacity-100',
              '[&:hover_.draft-selector:not(:has([data-disabled]))>svg]:opacity-0',
              '[&:hover_.draft-actions]:opacity-100 [&:focus-within_.draft-actions]:opacity-100',
              selected.has(item.key) && 'selected',
            )}
            key={item.key}
          >
            <span
              className={cn(
                'draft-selector [&_.checkbox]:absolute [&_.checkbox]:opacity-0 [&:focus-within_.checkbox]:opacity-100',
                '[&:focus-within>svg]:opacity-0 relative grid place-items-center shrink-0 w-4 h-6 text-muted',
              )}
            >
              <FileText size={17} />
              <Checkbox
                aria-label={'Select ' + subject}
                checked={selected.has(item.key)}
                disabled={!canDelete}
                onCheckedChange={(_, event) => onSelect(item.key, !!(event as MouseEvent).shiftKey)}
              />
            </span>
            <button
              className="draft-open flex min-w-0 flex-1 items-center gap-4 py-3 text-left focus-visible:-outline-offset-2 @max-[900px]/mail:gap-3"
              onClick={() => onOpen(item)}
            >
              <span className="min-w-0 flex-1">
                <strong
                  className="block truncate text-[13px] font-medium text-foreground"
                  title={subject}
                >
                  {subject}
                </strong>
                <span className="mt-0.5 block truncate text-[12px] text-muted" title={subtitle}>
                  {subtitle}
                </span>
              </span>
              <small
                className={cn(
                  'shrink-0 text-[12px] text-muted',
                  item.kind === 'local' &&
                    item.draft.status === 'uncertain' &&
                    'font-medium text-draft',
                  item.kind === 'local' &&
                    item.draft.status === 'sending' &&
                    'font-medium text-primary',
                )}
              >
                {item.kind === 'server'
                  ? 'Server draft'
                  : item.draft.status === 'uncertain'
                    ? 'Delivery unconfirmed'
                    : item.draft.status === 'sending'
                      ? sendingLabel(held.find((h) => h.draftId === item.draft.id))
                      : 'Saved draft'}
              </small>
              {account && (
                <AccountMark
                  account={account}
                  size={16}
                  title={account.name + ' · ' + account.email}
                />
              )}
              <time
                className="min-w-15 shrink-0 text-right text-[12px] tabular-nums text-muted"
                dateTime={date}
                title={new Date(date).toLocaleString()}
              >
                {shortDate(date)}
              </time>
            </button>
            <span className="draft-actions size-7.25 shrink-0 opacity-0 transition-opacity duration-100">
              {canDelete && (
                <IconButton
                  className="[&:hover:not(:disabled)]:bg-danger/10 [&:hover:not(:disabled)]:text-danger"
                  label="Delete draft"
                  shortcut={keys('trash')}
                  onClick={() => onDelete([item.key])}
                >
                  <Trash2 size={15} />
                </IconButton>
              )}
            </span>
          </div>
        )
      })}
    </div>
  )
}

export function DraftSelectionBar({
  count,
  total,
  onSelectAll,
  onDelete,
  onClear,
}: {
  count: number
  total: number
  onSelectAll: () => void
  onDelete: () => void
  onClear: () => void
}) {
  const keys = useShortcutText()
  return (
    <div
      className={cn(
        'selection-bar absolute z-10 bottom-12.5 left-[50%] transform-[translateX(-50%)] flex items-center gap-1.25',
        'py-2.5 px-3 max-w-[calc(100%_-_24px)] whitespace-nowrap border border-solid border-border-strong rounded-xl',
        'bg-raised shadow-[0_8px_28px_#0003,_0_2px_5px_#0002] animate-[selection-appear_140ms_ease-out]',
        '@max-[440px]/mail:gap-[2px] @max-[440px]/mail:p-2 @max-[440px]/mail:[&_.toolbar-divider]:my-0',
        '@max-[440px]/mail:[&_.toolbar-divider]:mx-[2px]',
      )}
      role="region"
      aria-label="Selection actions"
    >
      <div className="selection-summary flex flex-col gap-[2px] min-w-20.5 py-0 px-1.5 @max-[440px]/mail:min-w-18.5 @max-[440px]/mail:py-0 @max-[440px]/mail:px-1">
        <span
          className="selection-count text-[12px] text-foreground font-medium tabular-nums"
          role="status"
        >
          {count.toLocaleString()} selected
        </span>
        {total > count && (
          <button
            className="border-0 bg-none bg-transparent text-primary text-[11px] p-0 text-left hover:underline"
            onClick={onSelectAll}
          >
            Select all {total.toLocaleString()}
          </button>
        )}
      </div>
      <span className="toolbar-divider w-[1px] h-4.25 bg-border-strong my-0 mx-1" />
      <IconButton
        label={count > 1 ? 'Delete drafts' : 'Delete draft'}
        shortcut={keys('trash')}
        onClick={onDelete}
      >
        <Trash2 size={16} />
      </IconButton>
      <span className="toolbar-divider w-[1px] h-4.25 bg-border-strong my-0 mx-1" />
      <IconButton label="Clear selection" shortcut={keys('back')} onClick={onClear}>
        <X size={14} />
      </IconButton>
    </div>
  )
}
