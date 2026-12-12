import { cn } from '@inlark/ui'
import {
  Archive,
  Check,
  Copy,
  ExternalLink,
  Lock,
  Mail,
  MailOpen,
  Paperclip,
  Star,
  Trash2,
} from '@inlark/ui/icons'
import { Checkbox, IconButton } from '@inlark/ui'
import { Tooltip } from '@base-ui/react/tooltip'
import { isDraft, type Account, type AuthValue, type Conversation } from '@inlark/core'
import { authKey, authLabel, linkHost, SwapLabel, useAuthCopied } from './auth-action'
import { shortDate } from './mail-date'
import { SenderAvatar } from './SenderAvatar'
import { AccountMark } from './AccountMark'
import { HintIconButton } from './HintIconButton'
import { actionLimit } from './account-limits'
import { useShortcutText } from './shortcuts'

export function senderLabel(conversation: Conversation) {
  return conversation.from.map((sender) => sender.name || sender.email.split('@')[0]).join(', ')
}

/** Copies the row's code, or opens its link, without opening the conversation. */
function RowAuth({
  candidate,
  copyKey,
  shortcut,
  onRun,
}: {
  candidate: AuthValue
  copyKey: string
  shortcut?: string
  onRun: () => void
}) {
  const copied = useAuthCopied(copyKey)
  const code = candidate.type === 'code'
  const label = authLabel(candidate)
  const host = code ? '' : linkHost(candidate.value)
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        render={
          <button
            type="button"
            className={cn(
              // It shrinks, truncating its text, rather than letting a narrow row overflow; narrow
              // rows cap it so a long code cannot crowd out the sender.
              'row-auth inline-flex items-center gap-1.5 h-6 max-w-60 min-w-0 px-2 rounded-md shrink',
              '@max-[680px]/mail:max-w-36 @max-[440px]/mail:max-w-26',
              'border border-border-strong bg-field text-foreground text-[12px] leading-none',
              'transition-[background-color,border-color,color] duration-120 ease-[ease]',
              'hover:bg-strong/8 hover:border-foreground/25 hover:text-strong',
              '[&_svg]:shrink-0 [&_svg]:text-muted',
              'hover:[&_svg]:text-secondary [.unread_&]:text-strong',
              copied && '[&_svg]:text-success! border-border-strong',
              // Like the time, it gives way where a compact row has no room for it; the shortcut
              // and the reader still offer the value.
              '@max-[440px]/mail:[.density-compact_&]:hidden',
            )}
            aria-label={code ? 'Copy code ' + candidate.value : label + ', opens ' + host}
            onClick={(event) => {
              event.stopPropagation()
              onRun()
            }}
            // Activating the button with the keyboard must not reach the global Enter shortcut,
            // which would open the conversation and cancel the button's own click.
            onKeyDown={(event) => {
              if (event.key === 'Enter' || event.key === ' ') event.stopPropagation()
            }}
          />
        }
      >
        {code ? (
          <>
            {copied ? <Check size={12} /> : <Copy size={12} />}
            <SwapLabel
              showAlternate={copied}
              label={<span className="font-mono tracking-wider">{candidate.value}</span>}
              alternate="Copied"
            />
          </>
        ) : (
          <>
            <ExternalLink size={12} />
            <span className="min-w-0 truncate @max-[440px]/mail:hidden">{label}</span>
            <span className="text-muted min-w-0 shrink-[4] truncate @max-[1100px]/mail:hidden">
              {host}
            </span>
          </>
        )}
      </Tooltip.Trigger>
      <Tooltip.Portal>
        <Tooltip.Positioner sideOffset={7}>
          <Tooltip.Popup className="tooltip flex gap-3 items-center py-1.5 px-2.25 bg-raised border border-solid border-border-strong rounded-md text-[11px] shadow-popup z-200 max-w-80">
            <span className="overflow-hidden text-ellipsis whitespace-nowrap">
              {/* The whole code, even where the button has to truncate it. */}
              {code ? 'Copy ' + candidate.value : label + ' · opens ' + host}
            </span>
            {shortcut && <kbd>{shortcut}</kbd>}
          </Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  )
}

export function ConversationRow({
  conversation: c,
  account: a,
  selected,
  focused,
  busy,
  showAccount,
  remoteImages,
  onOpen,
  onFocus,
  onSelect,
  onStar,
  onArchive,
  onTrash,
  onToggleRead,
  onAuth,
}: {
  conversation: Conversation
  account?: Account
  selected: boolean
  focused: boolean
  busy: boolean
  showAccount: boolean
  remoteImages: boolean
  onOpen: () => void
  onFocus: () => void
  onSelect: (range: boolean) => void
  onStar: () => void
  onArchive?: () => void
  onTrash?: () => void
  onToggleRead: () => void
  /** Copies the code or opens the link found in the shown message. */
  onAuth?: () => void
}) {
  const keys = useShortcutText()
  const moveLimit = actionLimit(a, 'move')
  const subject = c.subject || '(No subject)'
  // An unsent reply is flagged rather than counted, so it never reads as sent.
  const drafts = c.messages.filter(isDraft).length
  const count = c.count - drafts
  const auth = c.auth?.candidate &&
    onAuth && { candidate: c.auth.candidate, messageId: c.auth.messageId }
  return (
    <div
      className={cn(
        'mail-row relative flex h-(--row-height) cursor-pointer items-center gap-4 pr-5 pl-(--mail-gutter)',
        'border-b border-strong/4 text-[13.5px] hover:bg-hover light:border-strong/6',
        '[&:hover_.row-selector_.checkbox]:opacity-100 [&.selected_.row-selector_.checkbox]:opacity-100',
        '[&:hover_.unread-dot]:opacity-0 [&.selected_.unread-dot]:opacity-0 [&:hover_.row-star]:opacity-100',
        '[&:focus-within_.row-star]:opacity-100 [&:hover_.row-quick-actions]:opacity-100',
        '[&:hover_.row-quick-actions]:pointer-events-auto [&:focus-within_.row-quick-actions]:opacity-100',
        '[&:focus-within_.row-quick-actions]:pointer-events-auto @max-[900px]/mail:gap-3',
        '@max-[900px]/mail:pr-3.5',
        '@max-[680px]/mail:gap-3 @max-[680px]/mail:[.density-comfortable_&]:grid',
        '@max-[680px]/mail:[.density-comfortable_&]:grid-cols-[16px_minmax(0,_1fr)_auto]',
        '@max-[680px]/mail:[.density-comfortable_&]:grid-rows-[22px_20px]',
        '@max-[680px]/mail:[.density-comfortable_&]:gap-[2px_12px]',
        '@max-[680px]/mail:[.density-comfortable_&]:content-center',
        c.unread && 'unread bg-[color-mix(in_srgb,_var(--surface)_32%,_var(--bg))]',
        (selected || focused) && 'bg-selected hover:bg-selected',
        selected && 'selected',
        focused && 'focused shadow-[inset_2px_0_var(--accent)]',
      )}
      role="row"
      id={'mail-' + encodeURIComponent(c.key)}
      aria-selected={selected}
      onClick={onOpen}
      onMouseDown={onFocus}
    >
      <div
        className={cn(
          'row-selector relative w-4 shrink-0 h-6 flex items-center justify-center [&_.checkbox]:absolute',
          '[&_.checkbox]:opacity-0 [&:focus-within_.checkbox]:opacity-100 [&:focus-within_.unread-dot]:opacity-0',
          '@max-[680px]/mail:[.density-comfortable_&]:col-start-1 @max-[680px]/mail:[.density-comfortable_&]:row-start-1',
          '@max-[680px]/mail:[.density-comfortable_&]:row-end-3',
        )}
        role="gridcell"
        onClick={(event) => event.stopPropagation()}
      >
        <Checkbox
          aria-label={'Select ' + subject}
          checked={selected}
          disabled={busy}
          onCheckedChange={(_, event) => onSelect(!!(event as MouseEvent).shiftKey)}
        />
        <span
          className={cn(
            'unread-dot size-1.5 rounded-full bg-primary opacity-0 pointer-events-none [&.visible]:opacity-100',
            c.unread && 'visible',
          )}
        />
      </div>
      <div
        className={cn(
          'row-sender flex shrink-0 items-center gap-2.5 text-secondary w-[min(max(var(--sender-width,180px),min(14cqw,180px)),38%)]',
          '[&>span:not(.avatar)]:overflow-hidden [&>span:not(.avatar)]:text-ellipsis',
          '[&>span:not(.avatar)]:whitespace-nowrap [&_.avatar]:rounded-[7px]',
          '[.unread_&]:text-strong [.unread_&]:font-[570] [.density-compact_&_.avatar]:size-6!',
          '@max-[760px]/mail:[&_.avatar]:hidden',
          '@max-[680px]/mail:[.density-comfortable_&]:col-start-2 @max-[680px]/mail:[.density-comfortable_&]:row-start-1',
          '@max-[680px]/mail:[.density-comfortable_&]:w-auto @max-[680px]/mail:[.density-comfortable_&]:min-w-0',
          '@max-[440px]/mail:[.density-compact_&]:text-[11px]',
        )}
        role="gridcell"
      >
        <SenderAvatar
          name={c.from[0]?.name || c.from[0]?.email || '?'}
          email={c.from[0]?.email}
          color={a?.color}
          size={28}
          remoteImages={remoteImages}
        />
        <span title={c.from.map((sender) => sender.email).join(', ')}>{senderLabel(c)}</span>
        {count > 1 && (
          <small className="shrink-0 rounded-xs bg-strong/6 px-1 text-[10px] font-medium tabular-nums text-secondary">
            {count}
          </small>
        )}
        {drafts > 0 && (
          <span className="row-draft shrink-0 text-draft text-[11px] font-medium">Draft</span>
        )}
      </div>
      <div
        className={cn(
          'row-content flex-1 min-w-0 flex flex-col gap-[3px] overflow-hidden whitespace-nowrap',
          '[.density-compact_&]:flex-row [.density-compact_&]:gap-3 [.density-compact_&]:items-baseline',
          '@max-[680px]/mail:[.density-comfortable_&]:col-start-2 @max-[680px]/mail:[.density-comfortable_&]:col-end-4',
          '@max-[680px]/mail:[.density-comfortable_&]:row-start-2 @max-[680px]/mail:[.density-comfortable_&]:flex-row',
          '@max-[680px]/mail:[.density-comfortable_&]:gap-2.5 @max-[680px]/mail:[.density-comfortable_&]:items-baseline',
        )}
        role="gridcell"
      >
        <span
          title={subject}
          className={cn(
            'row-subject truncate text-foreground leading-[20px] [.unread_&]:text-strong',
            '[.unread_&]:font-[570] [.density-compact_&]:max-w-[75%] [.density-compact_&]:shrink-0',
            '@max-[900px]/mail:[.density-compact_&]:max-w-full @max-[680px]/mail:[.density-comfortable_&]:shrink-0',
            '@max-[680px]/mail:[.density-comfortable_&]:max-w-[75%] @max-[680px]/mail:[.density-comfortable_&]:text-[12px]',
            '@max-[440px]/mail:[.density-comfortable_&]:max-w-full @max-[440px]/mail:[.density-compact_&]:text-[12px]',
          )}
        >
          {subject}
        </span>
        <span className="row-preview truncate text-muted text-[12.5px] leading-[18px] @max-[900px]/mail:[.density-compact_&]:hidden @max-[440px]/mail:[.density-comfortable_&]:hidden">
          {c.preview ||
            // Encrypted mail has no readable preview; say why the line is empty.
            (c.messages.some((m) => m.security?.encrypted) && (
              <span className="row-encrypted inline-flex items-center gap-1.5 text-muted">
                <Lock size={11} />
                Encrypted message
              </span>
            ))}
        </span>
      </div>
      <div
        className={cn(
          'row-meta relative flex shrink-0 items-center gap-2.5 text-muted [&_time]:min-w-15 [&_time]:text-right',
          '[&_time]:text-[11.5px] [&_time]:tabular-nums [.unread_&_time]:text-secondary @max-[680px]/mail:[.density-comfortable_&]:col-start-3',
          '@max-[680px]/mail:[.density-comfortable_&]:row-start-1 @max-[680px]/mail:[.density-comfortable_&]:gap-1.75',
          '@max-[680px]/mail:[&_time]:text-[11px] @max-[680px]/mail:[&_time]:min-w-14 @max-[680px]/mail:gap-1.5',
          '@max-[440px]/mail:[.density-compact_&_time]:hidden',
          // With a code or link, this end may shrink (the button truncates) instead of overflowing.
          auth && 'min-w-0 shrink',
        )}
        role="gridcell"
      >
        {auth && onAuth && (
          <RowAuth
            candidate={auth.candidate}
            copyKey={authKey(c.accountId, auth.messageId)}
            shortcut={keys('authAction')}
            onRun={onAuth}
          />
        )}
        <div
          className={cn(
            'row-meta-end flex shrink-0 items-center justify-end gap-[inherit]',
            // Beside a code or link, this end of the row is at least as wide as the quick actions
            // that cover it on hover (right-7.5, three w-7.25 buttons, gaps, padding, border), so
            // they never cover the button at any width.
            'min-w-[calc(--spacing(7.5)+--spacing(7.25)*3+10px)] @max-[440px]/mail:[.density-compact_&]:min-w-0',
          )}
        >
          {/* Other rows keep the slot so their previews end evenly; beside a code or link it
              would only leave a gap. */}
          {(c.hasAttachment || !auth) && (
            <span className="row-attachment w-3.5">
              {c.hasAttachment && <Paperclip size={14} aria-label="Has attachments" />}
            </span>
          )}
          {a && showAccount && <AccountMark account={a} size={16} title={a.name} />}
          <time dateTime={c.receivedAt} title={new Date(c.receivedAt).toLocaleString()}>
            {shortDate(c.receivedAt)}
          </time>
          <button
            className={cn(
              'row-star grid place-items-center bg-none bg-transparent border-0 rounded-sm p-1.25 text-faint opacity-0',
              'transition-[opacity,color,background-color] duration-120 ease-[ease]',
              '[&_svg]:[transition:fill_120ms_ease,_transform_160ms_cubic-bezier(0.3,_1.5,_0.6,_1)] [&.starred]:opacity-100',
              '[&:hover:not(:disabled)]:text-secondary [&:hover:not(:disabled)]:bg-strong/8',
              '[&:active:not(:disabled)_svg]:transform-[scale(0.85)] [&.starred]:text-star',
              '[&.starred:hover:not(:disabled)]:text-star [&.starred_svg]:fill-current @max-[680px]/mail:p-[3px]',
              c.starred && 'starred [&:is(svg)]:fill-current text-star',
            )}
            aria-label={(c.starred ? 'Unstar ' : 'Star ') + subject}
            aria-pressed={c.starred}
            disabled={busy}
            onClick={(event) => {
              event.stopPropagation()
              onStar()
            }}
          >
            <Star size={14} />
          </button>
        </div>
        <div
          className="row-quick-actions absolute right-7.5 flex gap-0.5 rounded-lg border border-border-strong bg-raised p-0.5 shadow-[0_2px_6px_#0002] opacity-0 pointer-events-none"
          onClick={(event) => event.stopPropagation()}
        >
          <IconButton
            label={c.unread ? 'Mark as read' : 'Mark as unread'}
            shortcut={keys(c.unread ? 'read' : 'unread')}
            disabled={busy}
            onClick={onToggleRead}
          >
            {c.unread ? <MailOpen size={15} /> : <Mail size={15} />}
          </IconButton>
          {onArchive && (
            <HintIconButton
              label="Archive"
              shortcut={keys('archive')}
              disabled={busy}
              hint={moveLimit}
              onClick={onArchive}
            >
              <Archive size={15} />
            </HintIconButton>
          )}
          {onTrash && (
            <HintIconButton
              label="Move to trash"
              className="[&:hover:not(:disabled)]:bg-danger/10 [&:hover:not(:disabled)]:text-danger"
              shortcut={keys('trash')}
              disabled={busy}
              hint={moveLimit}
              onClick={onTrash}
            >
              <Trash2 size={15} />
            </HintIconButton>
          )}
        </div>
      </div>
    </div>
  )
}
