import { cn } from '@inlark/ui'
import {
  Fragment,
  useEffect,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type ReactNode,
} from 'react'
import {
  Archive,
  ChevronDown,
  Folder,
  Inbox,
  MoreHorizontal,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  Search,
  Send,
  SquarePen,
  Settings as SettingsIcon,
  ShieldX,
  Star,
  Trash2,
  FileText,
  Key,
  WifiOff,
} from '@inlark/ui/icons'
import { Button, Dropdown, IconButton, MenuItem, Spinner } from '@inlark/ui'
import { Wordmark } from '@inlark/ui/components/wordmark'
import type { Account, Mailbox, View } from '@inlark/core'
import appIcon from '../../../resources/icon-mark.svg?no-inline'
import { AccountMark } from './AccountMark'
import { ShortcutHint, useShortcutText, type ShortcutId } from './shortcuts'
import { useEncryption } from './encryption-ui'
import { SupportCard } from './SupportCard'
import { FirstKeysCard } from './FirstKeysCard'
import { firstKeysSnapshot, subscribeFirstKeys } from './first-keys'
import { folderPath, folderRows, foldersInside, folderTree, type FolderNode } from './folder-tree'

export const views: { id: View; title: string; icon: typeof Inbox; shortcut?: ShortcutId }[] = [
  { id: 'inbox', title: 'Inbox', icon: Inbox, shortcut: 'goInbox' },
  { id: 'starred', title: 'Starred', icon: Star, shortcut: 'goStarred' },
  { id: 'sent', title: 'Sent', icon: Send, shortcut: 'goSent' },
  { id: 'drafts', title: 'Drafts', icon: FileText, shortcut: 'goDrafts' },
  { id: 'archive', title: 'Archive', icon: Archive, shortcut: 'goArchive' },
  { id: 'junk', title: 'Spam', icon: ShieldX, shortcut: 'goSpam' },
  { id: 'trash', title: 'Trash', icon: Trash2, shortcut: 'goTrash' },
]
const navItem = cn(
  'nav-item my-0.5 flex h-(--nav-height) w-full items-center gap-2.5 rounded-[7px] px-2.5 text-left text-[13px] text-secondary',
  'transition-colors duration-120 hover:bg-hover hover:text-foreground focus-visible:-outline-offset-2',
  '[&>svg]:text-muted [&>span:not(.account-mark,.shortcut-keys)]:flex-1 [&>span:not(.account-mark,.shortcut-keys)]:truncate',
  '[&>.account-mark]:-mx-[0.5px] [&_small]:text-[11px] [&_small]:tabular-nums [&_small]:text-muted',
  '[&.active]:bg-primary/12 [&.active]:font-[550] [&.active]:text-strong [&.active>svg]:text-primary [&.active>small]:text-primary',
  '[.sidebar-collapsed_&]:justify-center [.sidebar-collapsed_&]:p-1.75',
)
/** Views listed below each account. Drafts has one list for every account. */
const accountViews = views.filter((v) => v.id !== 'drafts')
/** Nested folders stop moving right after this many levels, so their names stay readable. */
const maxIndent = 5
const statusLabel: Record<Account['status'], string> = {
  connecting: 'connecting',
  connected: 'connected',
  offline: 'offline',
  authentication: 'needs sign-in',
  error: 'unavailable',
}
/** Open or closed state by ID, remembered on this device. */
function useSavedFlags(key: string) {
  const [flags, setFlags] = useState<Record<string, boolean>>(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(key) || '{}')
      return saved && typeof saved === 'object' && !Array.isArray(saved) ? saved : {}
    } catch {
      return {}
    }
  })
  useEffect(() => {
    localStorage.setItem(key, JSON.stringify(flags))
  }, [key, flags])
  return [flags, setFlags] as const
}

/**
 * One line of an account's folder tree. The arrow sits in front of the icon, so folders with and
 * without others inside them line up.
 */
function TreeItem({
  name,
  depth = 0,
  open,
  onToggle,
  children,
}: {
  name: string
  depth?: number
  /** Absent when there is nothing inside to show or hide. */
  open?: boolean
  onToggle: () => void
  children: ReactNode
}) {
  return (
    <div
      className={cn(
        'folder-nav-row relative flex items-center [&_.nav-item]:min-w-0 [&_.nav-item]:flex-1 [&_.nav-item]:pl-[calc(10px+var(--indent))]',
        // The menu takes the place of the unread count while the row is in use, leaving names more room.
        '[&>.button]:absolute [&>.button]:right-0.5 [&>.button]:opacity-0',
        '[&:is(:hover,:has(:focus-visible,[data-popup-open]))>.button]:opacity-100',
        '[&:is(:hover,:has(:focus-visible,[data-popup-open])):has(>.button)_.nav-item]:pr-8',
        '[&:is(:hover,:has(:focus-visible,[data-popup-open])):has(>.button)_small]:hidden',
      )}
      style={{ '--indent': Math.min(depth, maxIndent) * 12 + 'px' } as CSSProperties}
    >
      {children}
      {open !== undefined && (
        <button
          className="folder-toggle absolute inset-y-0.5 left-[calc(var(--indent)-6px)] grid w-4.5 place-items-center rounded-sm text-faint transition-colors duration-120 hover:text-foreground focus-visible:-outline-offset-2"
          aria-expanded={open}
          aria-label={'Folders in ' + name}
          title={open ? 'Hide folders inside' : 'Show folders inside'}
          onClick={onToggle}
        >
          <ChevronDown
            size={11}
            strokeWidth={2}
            className={cn('transition-transform duration-120', !open && '-rotate-90')}
          />
        </button>
      )}
    </div>
  )
}

export function Sidebar({
  accounts,
  boxesByAccount,
  route,
  view,
  draftCount,
  hasServerDrafts,
  sendingIssues,
  unreadCount,
  accountUnread,
  collapsed,
  onToggleCollapsed,
  onSearch,
  onCompose,
  onNavigate,
  onSettings,
  onShortcuts,
  onFolderAction,
}: {
  accounts: Account[]
  boxesByAccount: Record<string, Mailbox[]>
  route: { account?: string; folder?: string }
  view: View
  draftCount: number
  hasServerDrafts: boolean
  /** Sends that still need a decision, shown in Drafts. */
  sendingIssues: number
  unreadCount: number
  accountUnread: Record<string, number>
  collapsed: boolean
  onToggleCollapsed: () => void
  onSearch: () => void
  onCompose: () => void
  onNavigate: (next: { view: View; account?: string; folder?: string }) => void
  /** `addAccount` opens the accounts on connecting another one. */
  onSettings: (tab: 'accounts' | 'general' | 'encryption' | 'addAccount') => void
  onShortcuts: () => void
  onFolderAction: (
    operation: 'create' | 'rename' | 'delete',
    accountId: string,
    folder?: Mailbox,
  ) => void
}) {
  const keys = useShortcutText()
  const go = onNavigate
  // A private key without a backup stays visible here until it is backed up, even if postponed.
  const encryption = useEncryption()
  const needsBackup = encryption.data?.keys.some(
    (key) =>
      (key.sources.includes('own') || key.sources.includes('import')) &&
      key.backup !== undefined &&
      key.backup !== 'done',
  )
  // Transient connecting states already show a spinner on the account row.
  const unavailable = accounts.filter((a) => a.status !== 'connected' && a.status !== 'connecting')
  const statusText =
    unavailable.length === 1
      ? unavailable[0].name + ' ' + statusLabel[unavailable[0].status]
      : unavailable.length + ' accounts unavailable'
  const sendingText =
    sendingIssues === 1 ? '1 message needs attention' : sendingIssues + ' messages need attention'
  // Cards above Settings stay out of a collapsed sidebar and out of the way of a problem.
  const quiet = collapsed || !!needsBackup || sendingIssues > 0 || unavailable.length > 0
  const learningKeys =
    useSyncExternalStore(subscribeFirstKeys, firstKeysSnapshot).phase === 'active'
  const [accountsExpanded, setAccountsExpanded] = useState(
    () => localStorage.getItem('sidebar-accounts-expanded') !== 'false',
  )
  const [accountExpanded, setAccountExpanded] = useSavedFlags('sidebar-account-expanded')
  // Folders start open, so nesting never hides one the user hasn't seen yet.
  const [folderClosed, setFolderClosed] = useSavedFlags('sidebar-folder-closed')
  const isOpen = ({ box }: FolderNode) => !folderClosed[box.accountId + '/' + box.id]
  const toggleFolder = ({ box }: FolderNode) => {
    const key = box.accountId + '/' + box.id
    setFolderClosed(({ [key]: closed, ...others }) =>
      closed ? others : { ...others, [key]: true },
    )
  }
  /** What a closed folder keeps out of sight, so it can stand in for the folders inside it. */
  const hiddenIn = (node?: FolderNode) => {
    const hidden = node && !isOpen(node) ? foldersInside(node) : []
    return {
      unread: hidden.reduce((sum, box) => sum + box.unreadEmails, 0),
      current: hidden.some((box) => route.account === box.accountId && route.folder === box.id),
    }
  }
  useEffect(() => {
    localStorage.setItem('sidebar-accounts-expanded', String(accountsExpanded))
  }, [accountsExpanded])
  // Lay out labels at their final width while only the outer rail changes size.
  const content = (
    <div className="relative flex h-full w-[var(--rail)] flex-col px-3 [--nav-height:clamp(28px,5vh_-_3px,34px)] [.sidebar-collapsed_&]:px-2.25 max-[700px]:px-2.5">
      <div
        className={cn(
          'sidebar-brand h-(--mail-header) flex items-center gap-1.5 py-0 px-2 shrink-0 [.sidebar-collapsed_&]:justify-center',
          '[.sidebar-collapsed_&]:p-1.25 max-[1100px]:px-1.25 max-[700px]:px-[3px]',
        )}
      >
        <img
          className="brand-mark h-6 w-6 block shrink-0 light:brightness-0 max-[700px]:w-6 max-[700px]:h-6"
          src={appIcon}
          alt={collapsed ? 'inlark' : ''}
          width={24}
          height={24}
        />
        {!collapsed && (
          <Wordmark className="brand-wordmark text-white h-4 w-auto light:[color:#000] max-[1100px]:h-3.75 max-[700px]:h-3.5" />
        )}
      </div>
      <div
        className={cn(
          'sidebar-tools absolute top-0 right-3 flex h-(--mail-header) items-center gap-1 shrink-0 [&_.button]:p-0 [.sidebar-collapsed_&]:static',
          '[.sidebar-collapsed_&]:flex-col [.sidebar-collapsed_&]:gap-1.5 [.sidebar-collapsed_&]:h-auto',
          '[.sidebar-collapsed_&]:pb-3.75 [.sidebar-collapsed_&]:px-0 max-[700px]:right-1.75 max-[700px]:gap-[2px]',
          'max-[700px]:[&_.button]:w-6 max-[700px]:[&_.button]:h-6 max-[700px]:[&_.button]:min-h-6',
          '[@media(max-height:760px)]:[.sidebar-collapsed_&]:pb-3',
        )}
      >
        <IconButton
          className="size-8 min-h-8"
          label="Search and commands"
          shortcut={keys('commandMenu')}
          onClick={onSearch}
        >
          <Search size={17} />
        </IconButton>
        <IconButton
          className="sidebar-compose size-6.75 min-h-6.75 rounded-[7px] bg-raised text-strong"
          label="Compose"
          shortcut={keys('compose')}
          onClick={onCompose}
        >
          <SquarePen size={16} />
        </IconButton>
      </div>
      <div className="sidebar-scroll flex-1 min-h-0 overflow-y-hidden [scrollbar-gutter:stable] -mr-2.25 pt-0 pb-4 pr-[3px] pl-0 hover:overflow-y-auto focus-within:overflow-y-auto">
        <nav className="main-nav" aria-label="Mail views">
          {views
            .filter(
              (v) =>
                v.id !== 'drafts' ||
                draftCount > 0 ||
                hasServerDrafts ||
                sendingIssues > 0 ||
                view === 'drafts',
            )
            .map((v) => (
              <button
                key={v.id}
                title={
                  v.title +
                  (v.id === 'inbox' ? ' · ' + unreadCount + ' unread' : '') +
                  (v.shortcut && keys(v.shortcut) ? ' · ' + keys(v.shortcut) : '')
                }
                aria-current={view === v.id && !route.account && !route.folder ? 'page' : undefined}
                className={cn(
                  navItem,
                  !collapsed && 'first:mt-[calc((var(--mail-toolbar)-1px-var(--nav-height))/2)]',
                  v.id === 'archive' &&
                    'nav-secondary-start mt-2.5 [@media(max-height:760px)]:mt-1',
                  view === v.id && !route.account && !route.folder && 'active',
                )}
                onClick={() => go({ view: v.id })}
              >
                <v.icon size={17} strokeWidth={1.7} />
                {!collapsed && (
                  <>
                    <span>{v.title}</span>
                    {v.id === 'drafts' && draftCount > 0 && <small>{draftCount}</small>}
                    {v.id === 'inbox' && unreadCount > 0 && (
                      <small>{unreadCount.toLocaleString()}</small>
                    )}
                  </>
                )}
              </button>
            ))}
        </nav>
        {accounts.length > 0 && (
          <div
            className={cn(
              'sidebar-section-label mt-4 mb-1 mx-2.5 border-t border-border pt-3 box-content flex justify-between items-center text-muted text-[11px]',
              'font-medium h-6 [.sidebar-collapsed_&]:h-0 [.sidebar-collapsed_&]:mt-3 [.sidebar-collapsed_&]:mb-0',
              '[.sidebar-collapsed_&]:mx-0 [@media(max-height:760px)]:mt-2 [@media(max-height:760px)]:pt-1.5',
            )}
          >
            {!collapsed && (
              <button
                className={cn(
                  'sidebar-section-toggle inline-flex items-center justify-between w-full h-full min-w-0 p-0 border-0 bg-none bg-transparent',
                  'text-inherit [font:inherit] cursor-pointer hover:text-foreground [&_svg]:shrink-0',
                  '[&_svg]:transition-[transform] [&_svg]:duration-120 [&_svg]:ease-[ease]',
                  '[&_svg.closed]:transform-[rotate(-90deg)]',
                )}
                aria-expanded={accountsExpanded}
                onClick={() => setAccountsExpanded((open) => !open)}
              >
                <span>Accounts</span>
                <ChevronDown size={12} className={cn(accountsExpanded ? '' : 'closed')} />
              </button>
            )}
          </div>
        )}
        {accounts.length > 0 && (accountsExpanded || collapsed) && (
          <nav className="account-nav" id="sidebar-accounts" aria-label="Accounts">
            {accounts.map((a) => {
              // Keep every identity in reach on first launch, then respect each saved choice.
              const expanded = accountExpanded[a.id] ?? accounts.length === 1
              const tree = !collapsed && expanded ? folderTree(boxesByAccount[a.id] || []) : []
              // Folders inside a special folder belong below its view, if it has one here.
              const folders = tree.flatMap((node) =>
                !node.box.role
                  ? [node]
                  : accountViews.some((v) => v.id === node.box.role)
                    ? []
                    : node.children,
              )
              const folderRow = (node: FolderNode, depth: number) => {
                const { box, children } = node
                const hidden = hiddenIn(node)
                const unread = box.unreadEmails + hidden.unread
                const current = route.folder === box.id && route.account === a.id
                return (
                  <TreeItem
                    key={box.id}
                    name={box.name}
                    depth={depth}
                    open={children.length ? isOpen(node) : undefined}
                    onToggle={() => toggleFolder(node)}
                  >
                    <button
                      className={cn(navItem, (current || hidden.current) && 'active')}
                      aria-current={current ? 'page' : undefined}
                      onClick={() =>
                        // Some folders only hold other folders and never any mail.
                        children.length && !box.rights.mayReadItems
                          ? toggleFolder(node)
                          : go({ view: 'all', account: a.id, folder: box.id })
                      }
                    >
                      <Folder size={15} strokeWidth={1.65} />
                      <span title={folderPath(node)}>{box.name}</span>
                      {unread > 0 && <small>{unread.toLocaleString()}</small>}
                    </button>
                    <Dropdown
                      trigger={
                        <Button variant="ghost" size="icon" aria-label={'Manage ' + box.name}>
                          <MoreHorizontal size={13} />
                        </Button>
                      }
                    >
                      <MenuItem
                        disabled={!box.rights.mayRename}
                        onClick={() => onFolderAction('rename', a.id, box)}
                      >
                        Rename folder
                      </MenuItem>
                      <MenuItem
                        danger
                        disabled={!box.rights.mayDelete}
                        onClick={() => onFolderAction('delete', a.id, box)}
                      >
                        Delete folder
                      </MenuItem>
                    </Dropdown>
                  </TreeItem>
                )
              }
              return (
                <div className="account-tree" key={a.id}>
                  <button
                    className={cn(
                      navItem,
                      'account-toggle font-medium text-foreground [&.account-current]:text-strong [&_.account-chevron]:ml-auto',
                      '[&_.account-chevron]:text-faint',
                      route.account === a.id &&
                        (collapsed || !expanded ? 'account-current active' : 'account-current'),
                    )}
                    title={
                      a.email +
                      ' · ' +
                      (a.status === 'connected' ? (accountUnread[a.id] || 0) + ' unread' : a.status)
                    }
                    aria-expanded={collapsed ? undefined : expanded}
                    aria-controls={!collapsed && expanded ? 'account-folders-' + a.id : undefined}
                    aria-label={collapsed ? a.name + ' inbox' : undefined}
                    onClick={() => {
                      if (collapsed) go({ view: 'inbox', account: a.id })
                      else setAccountExpanded((state) => ({ ...state, [a.id]: !expanded }))
                    }}
                  >
                    <AccountMark
                      account={a}
                      size={18}
                      className={cn(a.status !== 'connected' ? 'disconnected' : undefined)}
                    />
                    {!collapsed && (
                      <>
                        <span>{a.name}</span>
                        {a.status === 'connecting' ? (
                          <Spinner size={11} />
                        ) : a.status !== 'connected' ? (
                          <WifiOff
                            size={12}
                            className="account-offline text-faint"
                            aria-label="Not connected"
                          />
                        ) : accountUnread[a.id] ? (
                          <small>{accountUnread[a.id].toLocaleString()}</small>
                        ) : null}
                        <ChevronDown
                          size={12}
                          className={cn(
                            'account-chevron shrink-0 transition-[transform] duration-120 ease-[ease] [&.closed]:transform-[rotate(-90deg)]',
                            expanded ? '' : 'closed',
                          )}
                        />
                      </>
                    )}
                  </button>
                  {!collapsed && expanded && (
                    <div
                      className="account-children [&_.nav-item]:h-7 [&_.nav-item]:text-[12px] [&_.nav-item>svg]:shrink-0 mt-[1px] mb-2 mr-0 ml-4.5 pl-1.25 border-l border-solid border-l-border-strong"
                      id={'account-folders-' + a.id}
                      role="group"
                      aria-label={a.name + ' folders'}
                    >
                      {accountViews.map((v) => {
                        const node = tree.find((n) => n.box.role === v.id)
                        const hidden = hiddenIn(node)
                        const unread =
                          (v.id === 'inbox' ? accountUnread[a.id] || 0 : 0) + hidden.unread
                        const current = route.account === a.id && !route.folder && view === v.id
                        return (
                          <Fragment key={v.id}>
                            <TreeItem
                              name={v.title}
                              open={node?.children.length ? isOpen(node) : undefined}
                              onToggle={() => node && toggleFolder(node)}
                            >
                              <button
                                className={cn(navItem, (current || hidden.current) && 'active')}
                                aria-current={current ? 'page' : undefined}
                                onClick={() => go({ view: v.id, account: a.id })}
                              >
                                <v.icon size={15} strokeWidth={1.65} />
                                <span>{v.title}</span>
                                {unread > 0 && <small>{unread.toLocaleString()}</small>}
                              </button>
                            </TreeItem>
                            {node &&
                              isOpen(node) &&
                              folderRows(node.children, isOpen, 1).map((row) =>
                                folderRow(row, row.depth),
                              )}
                          </Fragment>
                        )
                      })}
                      {folderRows(folders, isOpen).map((row) => folderRow(row, row.depth))}
                      <button
                        className={cn(navItem, 'account-create-folder text-muted')}
                        onClick={() => onFolderAction('create', a.id)}
                      >
                        <Plus size={15} strokeWidth={1.65} />
                        <span>New folder</span>
                      </button>
                    </div>
                  )}
                </div>
              )
            })}
          </nav>
        )}
      </div>
      <div
        className={cn(
          "sidebar-bottom relative mt-auto pt-4 shrink-0 before:content-[''] before:absolute before:bottom-full",
          'before:left-0 before:right-0 before:h-4 before:bg-[linear-gradient(transparent,_var(--sidebar))]',
          'before:pointer-events-none [@media(max-height:760px)]:pt-1',
        )}
      >
        {needsBackup && (
          <button
            className={cn(
              navItem,
              'sidebar-backup text-draft [&>svg]:text-draft hover:bg-draft/10 hover:text-draft',
            )}
            title="Your encryption key isn’t backed up · back it up in Settings"
            aria-label="Your encryption key isn’t backed up. Back it up in Settings."
            onClick={() => onSettings('encryption')}
          >
            <Key size={15} strokeWidth={1.65} className="mx-px" />
            {!collapsed && <span>Back up your key</span>}
          </button>
        )}
        {sendingIssues > 0 && (
          <button
            className={cn(
              navItem,
              'sidebar-sending text-primary [&>svg]:text-primary hover:text-primary',
            )}
            title={sendingText + ' · review in Drafts'}
            aria-label={sendingText + '. Review in Drafts.'}
            onClick={() => go({ view: 'drafts' })}
          >
            <Send size={15} strokeWidth={1.65} className="mx-px" />
            {!collapsed && (
              <>
                <span>Send status</span>
                <small>{sendingIssues}</small>
              </>
            )}
          </button>
        )}
        {unavailable.length > 0 && (
          <button
            className={cn(
              navItem,
              'sidebar-status text-danger',
              '[&>svg]:text-danger hover:text-danger hover:bg-danger/10',
            )}
            title={unavailable.map((a) => a.email + ' · ' + statusLabel[a.status]).join('\n')}
            aria-label={statusText}
            onClick={() => onSettings('accounts')}
          >
            <WifiOff size={15} strokeWidth={1.65} className="mx-px" />
            {!collapsed && <span>{statusText}</span>}
          </button>
        )}
        <FirstKeysCard
          quiet={quiet}
          canAddAccount={accounts.length === 1}
          onAddAccount={() => onSettings('addAccount')}
          onShortcuts={onShortcuts}
        />
        {/* One card at a time: asking for support waits until the first keys are out of the way. */}
        <SupportCard
          connected={accounts.some((a) => a.status === 'connected')}
          quiet={quiet || learningKeys}
        />
        <div
          className={cn(
            'sidebar-footer flex min-h-(--mail-footer) items-center gap-1 border-t border-solid border-t-border',
            '[&>.nav-item]:min-w-0 [&>.nav-item_kbd]:opacity-0 [&>.nav-item_kbd]:transition-[opacity]',
            '[&>.nav-item_kbd]:duration-120 [&>.nav-item_kbd]:ease-[ease] [&>.nav-item:hover_kbd]:opacity-100',
            '[&>.nav-item:focus-visible_kbd]:opacity-100 [&>.button]:text-muted [.sidebar-collapsed_&]:flex-col',
            '[.sidebar-collapsed_&]:py-1.5',
          )}
        >
          {collapsed && (
            <IconButton
              label="Expand sidebar"
              shortcut={keys('toggleSidebar')}
              onClick={onToggleCollapsed}
            >
              <PanelLeftOpen size={15} />
            </IconButton>
          )}
          <button
            className={cn(navItem, !collapsed && 'my-0 h-7.5 flex-1')}
            title={'Settings' + (keys('settings') ? ' · ' + keys('settings') : '')}
            aria-label="Settings"
            onClick={() => onSettings('general')}
          >
            <SettingsIcon size={17} strokeWidth={1.7} />
            {!collapsed && (
              <>
                <span>Settings</span>
                <ShortcutHint
                  id="settings"
                  className="max-w-12 overflow-hidden max-[1100px]:hidden"
                />
              </>
            )}
          </button>
          {!collapsed && (
            <IconButton
              label="Collapse sidebar"
              shortcut={keys('toggleSidebar')}
              onClick={onToggleCollapsed}
            >
              <PanelLeftClose size={15} />
            </IconButton>
          )}
        </div>
      </div>
    </div>
  )
  return (
    <aside className="sidebar w-[var(--rail)] shrink-0 overflow-clip border-y border-transparent transition-[width] duration-180 ease-out motion-reduce:transition-none">
      {content}
    </aside>
  )
}
