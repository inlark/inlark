import { cn } from '@inlark/ui'
import { Fragment, useId, useState } from 'react'
import { Button, DatePicker, Modal, Select, Switch } from '@inlark/ui'
import { Folder, Mail } from '@inlark/ui/icons'
import type { MailAction, Mailbox, MailQuery } from '@inlark/core'
import { ShortcutEditor } from './ShortcutEditor'
import { views } from './Sidebar'
import type { LocationOption, MailLocation } from './search-scope'

export function ShortcutDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  return (
    <Modal
      open={open}
      onOpenChange={(value) => {
        if (!value) onClose()
      }}
      title="Keyboard shortcuts"
      description="Click any keys to change them, or + to add another. Letter shortcuts are paused while you type in a field."
      className={cn(
        'shortcut-modal [&_.shortcut-toolbar]:sticky [&_.shortcut-toolbar]:-top-5.75 [&_.shortcut-toolbar]:z-2',
        '[&_.shortcut-toolbar]:-mt-2.5 [&_.shortcut-toolbar]:-mb-1.5 [&_.shortcut-toolbar]:mx-0',
        '[&_.shortcut-toolbar]:py-2.5 [&_.shortcut-toolbar]:px-0 [&_.shortcut-toolbar]:bg-surface',
        'w-[min(760px,_calc(100vw_-_40px))]',
      )}
    >
      <ShortcutEditor />
    </Modal>
  )
}

const filterKeys = ['from', 'to', 'subject', 'after', 'before', 'hasAttachment'] as const

export function FilterDialog({
  open,
  filters,
  location,
  locations,
  onClose,
  onApply,
}: {
  open: boolean
  filters: Partial<MailQuery>
  /** The option for where the list is looking now. */
  location: string
  /** Places the results can be narrowed to, from `locationOptions`. */
  locations: readonly LocationOption[]
  onClose: () => void
  onApply: (filters: Partial<MailQuery>, location: MailLocation) => void
}) {
  const [values, setValues] = useState<Partial<MailQuery>>(filters)
  const [place, setPlace] = useState(location)
  const folderId = useId()
  return (
    <Modal
      open={open}
      onOpenChange={(value) => {
        if (!value) onClose()
      }}
      title="Filter conversations"
      description="Searches on the server, including mail that hasn’t loaded yet."
      className="filter-modal w-[min(520px,_calc(100vw_-_40px))]"
    >
      <form
        onSubmit={(event) => {
          event.preventDefault()
          const chosen =
            locations.find((option) => option.value === place) ||
            locations.find((option) => option.value === location)
          if (chosen) onApply(values, chosen.location)
        }}
      >
        <div className="filter-fields [&_input]:mt-1.5 [&_input]:text-[12px] grid grid-cols-[1fr_1fr] gap-[16px_12px]">
          <div className="filter-field [&>label]:block [&>label]:text-[12px] [&>label]:text-secondary filter-wide col-span-full">
            <label htmlFor={folderId}>Folder</label>
            <Select
              id={folderId}
              className="filter-folder mt-1.5"
              value={place}
              options={locations.map((option) => ({
                value: option.value,
                label: option.label,
                group: option.group,
                depth: option.depth,
                disabled: option.disabled,
                icon: option.location.folder
                  ? Folder
                  : option.view === 'all'
                    ? Mail
                    : views.find((v) => v.id === option.view)?.icon,
              }))}
              onValueChange={setPlace}
            />
          </div>
          {(['from', 'to'] as const).map((key) => (
            <label key={key}>
              {{ from: 'From', to: 'To' }[key]}
              <input
                value={values[key] || ''}
                placeholder="Name or address"
                onChange={(event) =>
                  setValues((current) => ({ ...current, [key]: event.target.value || undefined }))
                }
              />
            </label>
          ))}
          <label className="filter-wide col-span-full">
            Subject
            <input
              value={values.subject || ''}
              placeholder="Contains these words"
              onChange={(event) =>
                setValues((current) => ({ ...current, subject: event.target.value || undefined }))
              }
            />
          </label>
          <div className="filter-field [&_.filter-date-range]:mt-1.5 [&_.filter-date-range]:text-[12px] [&>span]:block [&>span]:text-[12px] [&>span]:text-secondary filter-wide col-span-full">
            <span>Date</span>
            <div className="filter-date-range grid grid-cols-[1fr_auto_1fr] items-center gap-2">
              {(['after', 'before'] as const).map((key, index) => (
                <Fragment key={key}>
                  {index > 0 && (
                    <span className="filter-date-separator text-[12px] text-faint">to</span>
                  )}
                  <DatePicker
                    aria-label={{ after: 'After', before: 'Before' }[key]}
                    placeholder={{ after: 'Start date', before: 'End date' }[key]}
                    value={values[key]?.slice(0, 10)}
                    onValueChange={(day) =>
                      setValues((current) => ({
                        ...current,
                        [key]: day ? new Date(day).toISOString() : undefined,
                      }))
                    }
                  />
                </Fragment>
              ))}
            </div>
          </div>
          <div
            className={cn(
              'filter-switch flex items-center justify-between gap-4 pt-4 border-t border-solid border-t-border',
              '[&_strong]:block [&_strong]:text-[12px] [&_strong]:font-normal [&_strong]:text-foreground [&_small]:block',
              '[&_small]:mt-[2px] [&_small]:text-[11px] [&_small]:text-muted filter-wide col-span-full',
            )}
          >
            <span>
              <strong>Has attachments</strong>
              <small>Only show conversations with files attached.</small>
            </span>
            <Switch
              aria-label="Has attachments"
              checked={!!values.hasAttachment}
              onCheckedChange={(checked) =>
                setValues((current) => ({ ...current, hasAttachment: checked || undefined }))
              }
            />
          </div>
        </div>
        <div
          className={cn(
            'modal-actions flex gap-2 [&>.modal-action-start]:mr-auto [&>.modal-action-start]:-ml-2.5',
            '[&>.modal-action-start]:text-muted [&>.modal-action-start:hover:not(:disabled)]:text-danger filter-actions',
            'justify-between mt-5.5 [&>.button-ghost]:-ml-2.5 [&>.button-ghost]:text-muted',
          )}
        >
          <Button
            variant="ghost"
            disabled={!filterKeys.some((key) => values[key])}
            onClick={() =>
              setValues((current) => ({
                ...current,
                ...Object.fromEntries(filterKeys.map((key) => [key, undefined])),
              }))
            }
          >
            Clear all
          </Button>
          <Button variant="primary" type="submit">
            Show results
          </Button>
        </div>
      </form>
    </Modal>
  )
}

export type FolderDialogState = {
  operation: 'create' | 'rename' | 'delete'
  accountId?: string
  folder?: Mailbox
}

export function FolderDialog({
  dialog,
  onClose,
  onSave,
}: {
  dialog?: FolderDialogState
  onClose: () => void
  onSave: (name: string) => void
}) {
  const [name, setName] = useState(dialog?.folder?.name || '')
  const operation = dialog?.operation
  // Renaming to the same name would only make a round trip to the server.
  const ready = !!name.trim() && !(operation === 'rename' && name.trim() === dialog?.folder?.name)
  return (
    <Modal
      open={!!dialog}
      onOpenChange={(open) => {
        if (!open) onClose()
      }}
      title={
        operation === 'delete'
          ? 'Delete “' + name + '”?'
          : operation === 'rename'
            ? 'Rename folder'
            : 'Create a folder'
      }
      description={
        operation === 'delete'
          ? 'The folder is deleted on the server. Messages that are also in other folders stay there.'
          : undefined
      }
    >
      <form
        onSubmit={(event) => {
          event.preventDefault()
          if (ready) onSave(name)
        }}
      >
        {operation !== 'delete' && (
          <label className="modal-field [&_input]:mt-1.5">
            Folder name
            <input autoFocus value={name} onChange={(event) => setName(event.target.value)} />
          </label>
        )}
        <div
          className={cn(
            'modal-actions flex justify-end gap-2 mt-6 [&>.modal-action-start]:mr-auto [&>.modal-action-start]:-ml-2.5',
            '[&>.modal-action-start]:text-muted [&>.modal-action-start:hover:not(:disabled)]:text-danger',
          )}
        >
          <Button onClick={onClose}>Cancel</Button>
          <Button
            type="submit"
            variant={operation === 'delete' ? 'danger' : 'primary'}
            disabled={!ready}
          >
            {operation === 'delete'
              ? 'Delete folder'
              : operation === 'rename'
                ? 'Rename folder'
                : 'Create folder'}
          </Button>
        </div>
      </form>
    </Modal>
  )
}

/** Names the action and how many conversations it reaches, so the choice is never vague. */
export function confirmActionCopy(action: MailAction, count: number) {
  const n = count.toLocaleString()
  const them = count === 1 ? 'this conversation' : 'all ' + n + ' conversations'
  if (action === 'destroy')
    return {
      title:
        count === 1
          ? 'Delete this conversation permanently?'
          : 'Delete ' + n + ' conversations permanently?',
      description:
        (count === 1 ? 'Its' : 'Their') +
        ' messages are removed from the server. This can’t be undone.',
      confirm: 'Delete permanently',
    }
  const copy: Record<Exclude<MailAction, 'destroy'>, [title: string, confirm: string]> = {
    archive: ['Archive ' + them + '?', 'Archive'],
    trash: ['Move ' + them + ' to trash?', 'Move to trash'],
    spam: ['Mark ' + them + ' as spam?', 'Mark as spam'],
    notSpam: ['Move ' + them + ' to the inbox?', 'Not spam'],
    read: ['Mark ' + them + ' as read?', 'Mark as read'],
    unread: ['Mark ' + them + ' as unread?', 'Mark as unread'],
    star: ['Star ' + them + '?', 'Star'],
    unstar: ['Remove the star from ' + them + '?', 'Remove star'],
    move: ['Move ' + them + '?', 'Move'],
    restore: ['Restore ' + them + ' to the inbox?', 'Restore'],
  }
  const [title, confirm] = copy[action]
  return {
    title,
    description:
      'Includes conversations that haven’t loaded yet. inlark tells you about any it couldn’t change.',
    confirm,
  }
}

export function ConfirmActionDialog({
  action,
  count,
  onClose,
  onConfirm,
}: {
  action?: MailAction
  /** How many conversations the action reaches. */
  count: number
  onClose: () => void
  onConfirm: (action: MailAction) => void
}) {
  // Keep the wording while the dialog fades out after the action is cleared.
  const [shown, setShown] = useState({ action, count })
  if (action && (action !== shown.action || count !== shown.count)) setShown({ action, count })
  const copy = shown.action && confirmActionCopy(shown.action, shown.count)
  return (
    <Modal
      open={!!action}
      onOpenChange={(open) => {
        if (!open) onClose()
      }}
      title={copy ? copy.title : ''}
      description={copy?.description}
    >
      <div
        className={cn(
          'modal-actions flex justify-end gap-2 mt-6 [&>.modal-action-start]:mr-auto [&>.modal-action-start]:-ml-2.5',
          '[&>.modal-action-start]:text-muted [&>.modal-action-start:hover:not(:disabled)]:text-danger',
        )}
      >
        <Button onClick={onClose}>Cancel</Button>
        <Button
          variant={shown.action === 'destroy' ? 'danger' : 'primary'}
          onClick={() => {
            if (action) onConfirm(action)
          }}
        >
          {copy?.confirm}
        </Button>
      </div>
    </Modal>
  )
}
