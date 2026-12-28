import { clearDecryptedCache } from './cache'
import { cn } from '@inlark/ui'
import {
  Fragment,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  lazy,
  Suspense,
} from 'react'
import { useInfiniteQuery, useQueries, useQuery } from '@tanstack/react-query'
import { useNavigate, useSearch } from '@tanstack/react-router'
import {
  Inbox,
  Search,
  PenLine,
  Archive,
  FileText,
  Trash2,
  Mail,
  Settings as SettingsIcon,
  ChevronDown,
  Keyboard,
  Coffee,
  SlidersHorizontal,
  MoreHorizontal,
  Check,
  X,
  RefreshCw,
  WifiOff,
  Rows3,
  Star,
  MailOpen,
  MailMinus,
  FolderInput,
  ShieldX,
  ShieldCheck,
  Reply,
  ReplyAll,
  Forward,
  Undo2,
  Send,
  Folder,
  FolderPlus,
  Moon,
  Sun,
  Monitor,
  PanelLeftOpen,
  PanelLeftClose,
  UserRound,
  Lock,
  LockOpen,
  LockKeyhole,
  Copy,
  ExternalLink,
} from '@inlark/ui/icons'
import { Button, Checkbox, Dropdown, MenuItem, IconButton, EmptyState, Spinner } from '@inlark/ui'
import {
  defaultSettings,
  isDraft,
  scopeKey,
  unlinkedServerDrafts,
  friendlyError,
  identitySignature,
  mailtoDraft,
  replyRecipients,
  replyTarget,
  type Address,
  type AuthValue,
  type Bootstrap,
  type Conversation,
  type Draft,
  type MailAction,
  type Mailbox,
  type MailQuery,
  type Message,
  type MutationTarget,
  type SubmissionSummary,
  type UpdateStatus,
  type View,
} from '@inlark/core'
import { api, isDemo } from './api'
import { queryClient, localDrafts, localSaveDraft, localDeleteDraft } from './cache'
import { Reader, type UnsubscribeState } from './Reader'
import { MoveDialog } from './MoveDialog'
import { folderPath, folderRows, folderTree } from './folder-tree'
import { CommandPalette, type Command } from './CommandPalette'
import { Sidebar, views } from './Sidebar'
import {
  ConversationList,
  ConversationListSkeleton,
  type ConversationListHandle,
} from './ConversationList'
import {
  DraftRows,
  DraftSelectionBar,
  deletable,
  draftAtOffset,
  draftForEditor,
  type DraftItem,
} from './DraftList'
import { longDate } from './mail-date'
import {
  ShortcutDialog,
  FilterDialog,
  FolderDialog,
  ConfirmActionDialog,
  type FolderDialogState,
} from './AppDialogs'
import { messageText } from './message-text'
import { signatureBlock, signatureText } from './signature'
import { textSignatureMarker } from './composer-document'
import type { ComposerMode } from './Composer'
import {
  conversationSelection,
  focusAfterRemoval,
  selectConversation,
  stepIndex,
} from './selection'
import {
  forgettable,
  isLeaving,
  leavesList,
  listConversations,
  nextAfterLoad,
  requestTime,
  targetKey,
  withPendingFlags,
  type ListPage,
  type PendingChange,
} from './pending-changes'
import {
  ignoreInputsForCommand,
  sameBinding,
  ShortcutHint,
  useShortcutHandlers,
  useShortcutText,
  useShortcuts,
} from './shortcuts'
import { emptyListState } from './empty-states'
import { AccountMark } from './AccountMark'
import { lockVault, useEncryption } from './encryption-ui'
import { useUnlock } from './encryption-actions'
import { HintIconButton } from './HintIconButton'
import { targetAccounts, targetLimit } from './account-limits'
import { newMessageAccount } from './compose-account'
import { SubmissionList } from './SendingStatus'
import { useHeldSends } from './held-sends'
import { ProgressToast, Toaster, toasts } from './Toasts'
import { AuthAnnouncer, authCommandLabel, authKey, linkHost, runAuth } from './auth-action'
import { undoOutcome, type LiveToast, type ToastInput } from './toast-stack'
import { IndexingMeter } from './IndexingMeter'
import { UpdateNotice } from './UpdateNotice'
import { openSupportPage } from './SupportCard'
import { offersAction } from './view-actions'
import {
  clearColorOverrides,
  countLightSwitch,
  defaultColors,
  useColorSwitch,
} from './message-colors'
import {
  draftMatches,
  locationOptions,
  matchesWords,
  validMailRoute,
  widerLocation,
  type MailLocation,
} from './search-scope'
import { version as packagedVersion } from '../../../package.json'
import { reloader } from './reload'
import { serial } from './serial'
import { Welcome } from './Welcome'
import { expectsAccounts } from './first-run'
import { noteFirstKey, restartFirstKeys, startFirstKeys, updateFirstKeys } from './first-keys'
const Composer = lazy(() => import('./Composer').then((m) => ({ default: m.Composer })))
const SettingsPanel = lazy(() => import('./Settings').then((m) => ({ default: m.SettingsPanel })))

const discardKeys = (item: DraftItem) =>
  item.kind === 'local' && item.draft.serverId
    ? [item.key, 'server:' + scopeKey(item.draft.accountId, item.draft.serverId)]
    : [item.key]
/** Reloads what the window shows; a burst of requests shares one reload. */
const refresh = reloader(queryClient)
/**
 * Sends changes to mail to the server one at a time, in the order they were made, though the
 * window shows each at once: the user's actions, their undos, and marking an opened conversation
 * read. A later change never overtakes an earlier one on the same conversation, and none can
 * change which conversations match while an action on every matching conversation lists them.
 */
const inOrder = serial()
const escapeHtml = (s: string) =>
  s.replace(
    /[&<>"']/g,
    (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]!,
  )
export function App() {
  const savedRoute = useSearch({ from: '/' }),
    navigate = useNavigate()
  const boot = useQuery({ queryKey: ['bootstrap'], queryFn: () => api.bootstrap() })
  const bootstrap: Bootstrap = boot.data || {
    accounts: [],
    settings: defaultSettings,
    secureStorage: false,
    demo: isDemo,
    version: packagedVersion,
  }
  const { accounts, settings } = bootstrap
  const route = boot.data ? validMailRoute(savedRoute, accounts) : savedRoute
  /** Whether this device had an account when inlark last ran, known before anything loads. */
  const [hadAccounts] = useState(() =>
    expectsAccounts(
      localStorage.getItem('has-accounts'),
      // Mail kept from an earlier session is restored before the window first renders.
      queryClient
        .getQueryCache()
        .findAll()
        .some((q) => q.queryKey[0] === 'mailboxes' || q.queryKey[0] === 'mail'),
    ),
  )
  useEffect(() => {
    if (boot.data) localStorage.setItem('has-accounts', String(accounts.length > 0))
  }, [!!boot.data, accounts.length])
  /**
   * Nothing is connected yet, so the window is the welcome screen instead of an empty mailbox.
   * A first launch stays blank for the moment it takes to find that out, rather than flashing
   * the mailbox's frame.
   */
  const firstRun = boot.data ? !accounts.length : !hadAccounts && !boot.isError
  /** Set while the window settles in after the first account was connected. */
  const [arriving, setArriving] = useState(false)
  const welcomed = useRef(false)
  useEffect(() => {
    if (!boot.data) return
    if (!accounts.length) welcomed.current = true
    else if (welcomed.current) {
      // The first account is connected, from the welcome screen or from Settings opened over it.
      welcomed.current = false
      updateFirstKeys(startFirstKeys)
      setArriving(true)
    }
  }, [!!boot.data, accounts.length])
  const view = (
    views.some((v) => v.id === route.view) || route.view === 'all' ? route.view : 'inbox'
  ) as View
  const [collapsed, setCollapsed] = useState(localStorage.getItem('sidebar-collapsed') === 'true')
  const [density, setDensity] = useState<'compact' | 'comfortable'>(() =>
    localStorage.getItem('mail-density') === 'comfortable' ? 'comfortable' : 'compact',
  )
  const encryption = useEncryption()
  const [unlock, unlockDialog] = useUnlock()
  const [settingsOpen, setSettingsOpen] = useState(false),
    [settingsTab, setSettingsTab] = useState('general'),
    [addingAccount, setAddingAccount] = useState(false)
  const [composer, setComposer] = useState<Draft>(),
    [composerMode, setComposerMode] = useState<ComposerMode>('writing'),
    [openingDraft, setOpeningDraft] = useState(false),
    [paletteOpen, setPaletteOpen] = useState(false),
    [help, setHelp] = useState(false)
  const [searchOpen, setSearchOpen] = useState(!!route.q),
    [search, setSearch] = useState(route.q || '')
  const [filters, setFilters] = useState<Partial<MailQuery>>({}),
    [filterOpen, setFilterOpen] = useState(false)
  const [selected, setSelected] = useState(new Set<string>()),
    [focused, setFocused] = useState(''),
    [matchingSelected, setAllMatching] = useState(false)
  const undoTarget = useSyncExternalStore(toasts.subscribe, toasts.undoTarget)
  /** Whether an action on every matching conversation is running; nothing else runs meanwhile. */
  const [busy, setBusy] = useState(false),
    [progress, setProgress] = useState('')
  /** Actions the list already shows as done while the server carries them out. */
  const [pending, setPending] = useState<readonly PendingChange[]>([]),
    pendingNow = useRef(pending),
    changeIds = useRef(0),
    /** How many of them the server hasn't answered yet. */
    [unanswered, setUnanswered] = useState(0)
  /** Keeps `pendingNow` current within the same event, for a key pressed twice in a row. */
  const updatePending = (
    update: (current: readonly PendingChange[]) => readonly PendingChange[],
  ) => {
    pendingNow.current = update(pendingNow.current)
    setPending(pendingNow.current)
  }
  /** Whether a held next or previous key is skimming past conversations. */
  const [skimming, setSkimming] = useState(false)
  const [updateStatus, setUpdateStatus] = useState<UpdateStatus>({ phase: 'idle' })
  const [folderDialog, setFolderDialog] = useState<FolderDialogState>()
  const [moveTargets, setMoveTargets] = useState<MutationTarget[]>(),
    [confirmAction, setConfirmAction] = useState<MailAction>()
  const shell = useRef<HTMLDivElement>(null),
    listRef = useRef<HTMLDivElement>(null),
    listHandle = useRef<ConversationListHandle>(null),
    navigation = useRef(0),
    offsets = useRef(new Map<string, number>()),
    lastRead = useRef(''),
    searchInput = useRef<HTMLInputElement>(null)
  const selectionAnchor = useRef<string | undefined>(undefined)
  const [draftSelected, setDraftSelected] = useState(new Set<string>()),
    draftAnchor = useRef<string | undefined>(undefined)
  const [unsubscribes, setUnsubscribes] = useState(new Map<string, 'pending' | 'done'>())
  // Keep successful deletions hidden for this session; delayed server results can still be stale.
  const [discarding, setDiscarding] = useState(new Set<string>())
  const pendingMailto = useRef<string | undefined>(undefined)
  const notify = (text: string, tone?: 'error' | 'info') => toasts.show({ text, tone })
  const fail = (error: unknown) => notify(friendlyError(error), 'error')
  const reopenDraft = (draft: Draft) =>
    void openDraft({ kind: 'local', key: 'local:' + draft.id, draft })
  const heldSends = useHeldSends({ onReopen: reopenDraft })
  const shortcuts = useShortcuts()
  const keys = useShortcutText()
  const explain = ({ account, reason }: { account: { name: string }; reason: string }) =>
    notify((accounts.length > 1 ? account.name + ' · ' : '') + reason, 'info')
  const account = accounts.find((a) => a.id === route.account),
    folderAccountId = account?.id || accounts[0]?.id || ''
  const boxes = useQuery({
    queryKey: ['mailboxes', folderAccountId],
    queryFn: () => api.mailboxes(folderAccountId),
    enabled: !!folderAccountId,
  })
  const mailboxCounts = useQueries({
    queries: accounts.map((a) => ({
      queryKey: ['mailboxes', a.id],
      queryFn: () => api.mailboxes(a.id),
      enabled: a.status === 'connected',
    })),
    combine: (results) =>
      results.reduce(
        (counts, result, index) => {
          const account = accounts[index]
          if (account) counts.boxesByAccount[account.id] = result.data || []
          if (account?.status !== 'connected') return counts
          for (const box of result.data || []) {
            if (box.role === 'inbox') {
              counts.unread += box.unreadEmails
              counts.byAccount[box.accountId] = box.unreadEmails
            }
            if (box.role === 'drafts') counts.drafts += box.totalEmails
          }
          return counts
        },
        {
          unread: 0,
          drafts: 0,
          byAccount: {} as Record<string, number>,
          boxesByAccount: {} as Record<string, Mailbox[]>,
        },
      ),
  })
  const currentFolder = boxes.data?.find((b) => b.id === route.folder)
  // A search narrows the list the user is looking at; it never moves them somewhere else.
  const query: MailQuery = useMemo(
    () => ({
      view,
      accountId: route.account,
      mailboxId: route.folder,
      text: route.q || undefined,
      ...filters,
    }),
    [view, route.account, route.folder, route.q, filters],
  )
  const queryId = JSON.stringify(query)
  useEffect(() => {
    setSelected(new Set())
    setDraftSelected(new Set())
    setAllMatching(false)
    setFocused('')
    selectionAnchor.current = undefined
    draftAnchor.current = undefined
  }, [queryId])
  // A notification or navigation cannot retarget a pending confirmation to a different message.
  useLayoutEffect(
    () => setConfirmAction(undefined),
    [queryId, route.thread, route.threadAccount, selected, focused, matchingSelected],
  )
  useLayoutEffect(() => {
    navigation.current++
  }, [queryId, route.thread, route.threadAccount])
  const mail = useInfiniteQuery({
    queryKey: ['mail', query],
    // Each page notes when it was asked for, to tell which actions it can't show yet.
    queryFn: async ({ pageParam }): Promise<ListPage> => {
      const requestedAt = requestTime()
      return { ...(await api.query(query, pageParam)), requestedAt }
    },
    initialPageParam: undefined as Record<string, number> | undefined,
    getNextPageParam: (last) => last.next,
    enabled: accounts.length > 0,
  })
  const conversations = useMemo(
    () => listConversations(mail.data?.pages || [], pending, queryId),
    [mail.data, pending, queryId],
  )
  // Failed page loads wait for Retry instead of starting another request on each render.
  const moreConversations = !!mail.hasNextPage && !mail.isError
  /** The pages of the list a change was made in, as they're kept now. */
  const listPages = (change: PendingChange) =>
    queryClient.getQueryData<{ pages: ListPage[] }>(['mail', JSON.parse(change.list)])?.pages
  useEffect(() => {
    if (pending.some((change) => forgettable(change, listPages(change))))
      updatePending((current) =>
        current.filter((change) => !forgettable(change, listPages(change))),
      )
  }, [pending, mail.data])
  const total = mail.data?.pages[0]?.total || 0
  // Accounts still indexing may be missing older mail, so their results are never the whole story.
  const incomplete = useMemo(
    () =>
      [...new Set(mail.data?.pages.flatMap((p) => p.incompleteAccounts || []) || [])]
        .map((id) => accounts.find((a) => a.id === id))
        .filter((a): a is (typeof accounts)[number] => !!a),
    [mail.data, accounts],
  )
  const drafts = useQuery({
    queryKey: ['drafts'],
    queryFn: async () => {
      const values = await Promise.all([api.drafts(), localDrafts()])
      const merged = new Map<string, Draft>()
      for (const draft of values[0])
        if (draft.encryption === 'encrypt') await localDeleteDraft(draft.id)
      for (const draft of values.flat()) {
        const old = merged.get(draft.id)
        if (
          !old ||
          (old.encryption !== 'encrypt' &&
            old.status !== 'sent' &&
            old.status !== 'uncertain' &&
            old.status !== 'sending' &&
            old.updatedAt < draft.updatedAt)
        )
          merged.set(draft.id, draft)
      }
      return [...merged.values()]
        .filter((d) => accounts.some((a) => a.id === d.accountId) && d.status !== 'sent')
        .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))
    },
    enabled: !!accounts.length,
  })
  // The server searches its own drafts; drafts that only exist here are matched on this device.
  const localDraftsHere = useMemo(
    () =>
      (drafts.data || []).filter(
        (draft) =>
          (!route.account || draft.accountId === route.account) &&
          (!route.q || draftMatches(draft, route.q)),
      ),
    [drafts.data, route.account, route.q],
  )
  const allDraftItems = useMemo<DraftItem[]>(
    () => [
      ...unlinkedServerDrafts(conversations, drafts.data || []).map((message) => ({
        kind: 'server' as const,
        key: 'server:' + scopeKey(message.accountId, message.id),
        message,
      })),
      ...localDraftsHere.map((draft) => ({
        kind: 'local' as const,
        key: 'local:' + draft.id,
        draft,
      })),
    ],
    [conversations, drafts.data, localDraftsHere],
  )
  const draftItems = useMemo(
    () => allDraftItems.filter((item) => !discarding.has(item.key)),
    [allDraftItems, discarding],
  )
  const selectableDrafts = useMemo(
    () => draftItems.filter(deletable).map((item) => item.key),
    [draftItems],
  )
  // Keep selection and focus on the rows the user can see. A server draft can become a local
  // draft, and a draft that is being sent or has been locked can no longer be deleted.
  const shown = useRef({ queryId, keys: [] as string[] })
  const rows = view === 'drafts' ? draftItems : conversations
  useLayoutEffect(() => {
    const before = shown.current
    const keys = rows.map((row) => row.key)
    shown.current = { queryId, keys }
    if (before.queryId !== queryId) return
    const present = new Set(keys)
    const allowed = view === 'drafts' ? new Set(selectableDrafts) : present
    const update = view === 'drafts' ? setDraftSelected : setSelected
    update((current) => {
      const kept = [...current].filter((key) => allowed.has(key))
      return kept.length === current.size ? current : new Set(kept)
    })
    if (!focused || present.has(focused)) return
    const next = focusAfterRemoval(
      before.keys,
      new Set(before.keys.filter((key) => !present.has(key))),
      focused,
      settings.afterArchive === 'previous' ? 'previous' : 'next',
    )
    if (next !== focused) setFocused(next ?? '')
  }, [rows, queryId])
  const loadingCount = mail.isLoading || (view === 'drafts' && drafts.isLoading)
  // Synced drafts can already be visible locally while the server list is still catching up.
  const draftTotal =
    view === 'drafts'
      ? Math.max(
          draftItems.length,
          total +
            localDraftsHere.filter((d) => !d.serverId).length -
            (allDraftItems.length - draftItems.length),
        )
      : 0
  const submissions = useQuery({
    queryKey: ['submissions'],
    queryFn: () => api.submissions(),
    enabled: !!accounts.length,
  })
  const pendingSends = (submissions.data || []).filter((s) =>
    accounts.some((a) => a.id === s.accountId),
  )
  const pendingSendsHere = pendingSends.filter(
    (s) =>
      (!route.account || s.accountId === route.account) &&
      (!route.q ||
        matchesWords(
          [s.subject, ...(s.rejected || []).flatMap((a) => [a.name, a.email])],
          route.q,
        )),
  )
  const readerAccount = accounts.find((a) => a.id === route.threadAccount)
  const listed = conversations.find(
    (c) => c.id === route.thread && c.accountId === route.threadAccount,
  )
  const thread = useQuery({
    queryKey: ['thread', route.threadAccount, route.thread],
    queryFn: () => api.conversation(route.threadAccount!, route.thread!),
    // While a held key skims past conversations, only the one it stops at is loaded.
    enabled: !!route.thread && !!readerAccount && !skimming,
    // Open instantly from the list summary; bodies arrive a moment later.
    placeholderData: listed
      ? [...listed.messages].sort((a, b) => a.receivedAt.localeCompare(b.receivedAt))
      : undefined,
  })
  /** The open conversation as the user left it, with read and star changes still on their way. */
  const threadMessages = useMemo(
    () =>
      thread.data && route.thread && route.threadAccount
        ? withPendingFlags(thread.data, pending, scopeKey(route.threadAccount, route.thread))
        : thread.data,
    [thread.data, pending, route.thread, route.threadAccount],
  )
  useEffect(() => {
    localStorage.setItem('mail-density', density)
  }, [density])
  const composerActive = !!composer && (composerMode === 'writing' || composerMode === 'popup')
  const blocked =
    composerActive ||
    openingDraft ||
    settingsOpen ||
    paletteOpen ||
    help ||
    filterOpen ||
    !!folderDialog ||
    !!moveTargets ||
    !!confirmAction
  const go = (next: Partial<typeof route>, reset = true) => {
    navigation.current++
    // In a narrow window the floating editor would cover the mail we just opened.
    if (composer && window.matchMedia('(width < 1120px)').matches) setComposerMode('minimized')
    if (reset) {
      setSelected(new Set())
      setDraftSelected(new Set())
      setAllMatching(false)
      setFilters({})
    }
    void navigate({ to: '/', search: reset ? next : { ...route, ...next } })
  }
  const back = () => {
    go({ thread: undefined, threadAccount: undefined }, false)
    lastRead.current = ''
  }
  const open = (c: Conversation) => {
    if (listRef.current) offsets.current.set(queryId, listRef.current.scrollTop)
    setFocused(c.key)
    go({ thread: c.id, threadAccount: c.accountId }, false)
  }
  const {
    targets,
    allMatching,
    starred: selectionStarred,
  } = conversationSelection(conversations, route, selected, focused, matchingSelected)
  const deselect = (keys: ReadonlySet<string>) =>
    setSelected((current) =>
      [...current].some((key) => keys.has(key))
        ? new Set([...current].filter((key) => !keys.has(key)))
        : current,
    )
  const act = async (
    action: MailAction,
    explicit?: MutationTarget[],
    mailboxId?: string,
    confirmed = false,
  ) => {
    // An action on every matching conversation runs alone, with its progress in the footer.
    if (busy) return
    const bulk = allMatching && !explicit
    // A server that can't do this safely explains why instead of failing halfway.
    const limit = targetLimit(
      accounts,
      bulk
        ? route.account
          ? [route.account]
          : accounts.map((a) => a.id)
        : targetAccounts(explicit || targets),
      action,
    )
    if (limit) {
      explain(limit)
      return
    }
    if (!confirmed && (bulk || action === 'destroy')) {
      setConfirmAction(action)
      return
    }
    // A conversation on its way out has already left; a key pressed again before the reader
    // moved on must not act on it twice.
    const chosen = (explicit || targets).filter((t) => !isLeaving(pendingNow.current, t))
    if (!chosen.length && !bulk) return
    const leaves = leavesList(action)
    // Triage flows straight into the next conversation instead of bouncing to the list.
    const current = conversations.findIndex(
      (c) => c.id === route.thread && c.accountId === route.threadAccount,
    )
    const preference = settings.afterArchive || 'next'
    const neighbor =
      route.thread && leaves && current >= 0 && preference !== 'list'
        ? preference === 'next'
          ? (conversations[current + 1] ?? conversations[current - 1])
          : (conversations[current - 1] ?? conversations[current + 1])
        : undefined
    // The window shows the action at once, and keeps showing it on anything asked for before the
    // server answered, whatever reloads meanwhile. The next action can be taken straight away.
    const change: PendingChange | undefined = bulk
      ? undefined
      : { id: ++changeIds.current, action, keys: new Set(chosen.map(targetKey)), list: queryId }
    const updateChange = (update: Partial<PendingChange>) =>
      change &&
      updatePending((current) => current.map((c) => (c.id === change.id ? { ...c, ...update } : c)))
    if (change) {
      updatePending((current) => [...current, change])
      setUnanswered((count) => count + 1)
      if (leaves) deselect(change.keys)
    } else setBusy(true)
    if (route.thread && (leaves || action === 'unread')) {
      if (neighbor) open(neighbor)
      else back()
    }
    try {
      const result = await inOrder(() =>
        bulk ? api.mutateAll(query, action) : api.mutate({ targets: chosen, action, mailboxId }),
      )
      // Whatever is asked for from now on shows what the server did, including what it couldn't.
      updateChange({ answeredAt: requestTime() })
      const count = bulk ? result.changed : chosen.length
      const text = result.failures.length
        ? result.changed + ' updated · ' + result.failures[0]
        : (count > 1 ? count.toLocaleString() + ' conversations · ' : '') +
          {
            archive: 'Archived',
            trash: 'Moved to trash',
            spam: 'Marked as spam',
            read: 'Marked as read',
            unread: 'Marked as unread',
            star: 'Starred',
            unstar: 'Star removed',
            move: 'Moved',
            restore: 'Restored to inbox',
            notSpam: 'Moved to inbox',
            destroy: 'Permanently deleted',
          }[action]
      toasts.show({
        tone: result.failures.length ? 'error' : undefined,
        text: result.undoable
          ? text +
            ` · Can undo ${result.undoable.toLocaleString()} of ${result.changed.toLocaleString()} messages`
          : text,
        undoId: result.undoId,
        undoTotal: result.undoable ? result.changed : undefined,
      })
      if (action === 'archive' && result.changed) noteFirstKey('archive')
      if (change) deselect(change.keys)
      else {
        setSelected(new Set())
        setAllMatching(false)
      }
    } catch (e) {
      // Nothing changed, so the conversations are shown as they were right away.
      if (change) updatePending((current) => current.filter((c) => c.id !== change.id))
      fail(e)
    } finally {
      if (change) setUnanswered((count) => count - 1)
      else {
        setBusy(false)
        setProgress('')
      }
      await refresh()
      // The open conversation has reloaded too; the change is forgotten once its list has.
      updateChange({ settled: true })
    }
  }
  const openMove = (chosen: MutationTarget[]) => {
    const limit = targetLimit(accounts, targetAccounts(chosen), 'move')
    if (limit) explain(limit)
    else if (chosen.length) setMoveTargets(chosen)
  }
  /** Why the current conversation or selection can't take this action, if it can't. */
  const unavailable = (action: MailAction) =>
    targetLimit(
      accounts,
      allMatching
        ? route.account
          ? [route.account]
          : accounts.map((a) => a.id)
        : targetAccounts(targets),
      action,
    )?.reason
  // A second compose, reply or mailto must never replace an open editor's unsaved work.
  const resumeComposer = (differentDraft: boolean) => {
    setComposerMode('writing')
    document.querySelector<HTMLElement>('.compose-editor')?.focus()
    if (differentDraft) notify('Save and close the current draft before opening another.', 'info')
  }
  const compose = async (
    message?: Message,
    kind: 'reply' | 'replyAll' | 'forward' = 'reply',
    partial: Partial<Draft> = {},
  ) => {
    if (composer) return resumeComposer(!!message || Object.keys(partial).length > 0)
    if (openingDraft) return
    const id =
      message?.accountId ||
      newMessageAccount(accounts, route.account, settings.defaultAccountId)?.id
    if (!id) {
      // With no account at all, the welcome screen is already asking for one.
      if (accounts.length) openSettings('accounts')
      return
    }
    try {
      const identities = await queryClient.fetchQuery({
        queryKey: ['identities', id],
        queryFn: () => api.identities(id),
      })
      if (!identities.length) {
        notify('This account has no permitted sending identities.', 'error')
        return
      }
      const recipients = message ? replyRecipients(message, identities, kind) : undefined
      const identity = recipients?.identity || identities[0]
      const signature = identitySignature(settings, identity)
      const who = (list: Address[]) =>
        list.map((a) => (a.name ? a.name + ' <' + a.email + '>' : a.email)).join(', ')
      const header = !message
        ? []
        : kind === 'forward'
          ? [
              '---------- Forwarded message ----------',
              'From: ' + who(message.from),
              'Date: ' + longDate(message.receivedAt),
              'Subject: ' + (message.subject || '(No subject)'),
              'To: ' + who(message.to),
              ...(message.cc.length ? ['Cc: ' + who(message.cc)] : []),
            ]
          : ['On ' + longDate(message.receivedAt) + ', ' + who(message.from) + ' wrote:']
      const body = message ? messageText(message) : ''
      const quote = message
        ? kind === 'forward'
          ? '<p>' +
            header.map(escapeHtml).join('<br/>') +
            '</p><p>' +
            escapeHtml(body).replace(/\n/g, '<br/>') +
            '</p>'
          : '<p>' +
            escapeHtml(header[0]) +
            '</p><blockquote><p>' +
            escapeHtml(body).replace(/\n/g, '<br/>') +
            '</p></blockquote>'
        : ''
      const html =
        '<p>' +
        escapeHtml(partial.text || '').replace(/\n/g, '<br/>') +
        '</p>' +
        (signature.format === 'html'
          ? signature.value.trim()
            ? signatureBlock(signature.value)
            : ''
          : signature.value
            ? '<p ' +
              textSignatureMarker +
              '=""><br/>' +
              escapeHtml(signature.value).replace(/\n/g, '<br/>') +
              '</p>'
            : '') +
        quote
      const text = [
        partial.text || '',
        signature.format === 'html' ? signatureText(signature.value) : signature.value,
        message
          ? header.join('\n') + '\n' + (kind === 'forward' ? body : body.replace(/^/gm, '> '))
          : '',
      ]
        .filter(Boolean)
        .join('\n\n')
      const draft: Draft = {
        id: crypto.randomUUID(),
        accountId: id,
        identityId: identity.id,
        to: kind === 'forward' ? [] : recipients?.to || [],
        cc: recipients?.cc || [],
        bcc: [],
        subject: message
          ? (kind === 'forward' ? 'Fwd: ' : /^re:/i.test(message.subject) ? '' : 'Re: ') +
            message.subject
          : '',
        attachments: [],
        updatedAt: new Date().toISOString(),
        status: 'local',
        ...(message?.security?.encrypted
          ? { encryption: 'encrypt' as const, encryptionRequired: true }
          : {}),
        ...(message && kind !== 'forward'
          ? {
              inReplyTo: message.messageId,
              references: [...(message.references || []), ...(message.messageId || [])],
              replyThreadId: message.threadId,
            }
          : {}),
        ...partial,
        html,
        text,
      }
      if (kind === 'forward' && message?.attachments?.length)
        draft.attachments = (
          await api.stageRemoteAttachments(id, message.attachments, draft.encryption === 'encrypt')
        ).map((a) => ({ ...a, cid: undefined }))
      setComposerMode('writing')
      setComposer((current) => current ?? draft)
    } catch (e) {
      fail(e)
    }
  }
  const onMailto = (url: string) => {
    try {
      if (!accounts.length) {
        // The welcome screen is already asking for an account; the message opens once one exists.
        pendingMailto.current = url
        notify('Connect an account and inlark starts your message.', 'info')
        return
      }
      void compose(undefined, 'reply', mailtoDraft(url))
    } catch (e) {
      fail(e)
    }
  }
  /**
   * `repeat` is set for the repeats of a held key, which skim without loading each conversation.
   * `byKey` is set when a shortcut asked for the step, rather than a button in the reader.
   */
  const step = (delta: number, repeat = false, byKey = false) => {
    if (view === 'drafts' && !route.thread) {
      const next = draftAtOffset(draftItems, focused, delta)
      if (next && next.key !== focused) {
        setFocused(next.key)
        if (byKey) noteFirstKey('move')
      }
      return
    }
    if (repeat && route.thread) setSkimming(true)
    if (
      route.thread &&
      delta > 0 &&
      listed &&
      listed.key === conversations.at(-1)?.key &&
      mail.hasNextPage
    ) {
      if (mail.isFetchingNextPage) return
      const requested = ++navigation.current
      void mail
        .fetchNextPage()
        .then((result) => {
          // A slow page must not reopen the reader after Back or a step the other way.
          if (requested !== navigation.current || !result.data) return
          const next = nextAfterLoad(result.data.pages, pendingNow.current, queryId, listed.key)
          if (next) {
            if (byKey) noteFirstKey('move')
            open(next)
          }
        })
        .catch((e) => fail(e))
      return
    }
    const current = conversations.findIndex((c) =>
      route.thread
        ? c.id === route.thread && c.accountId === route.threadAccount
        : c.key === focused,
    )
    const target = stepIndex(conversations.length, current, delta)
    const next = conversations[target]
    if (next) {
      // A key pressed at the end of the list goes nowhere, and has taught nothing.
      if (byKey && target !== current) noteFirstKey('move')
      if (route.thread) open(next)
      else {
        setFocused(next.key)
        listRef.current?.focus({ preventScroll: true })
        listHandle.current?.scrollToConversation(next.key)
      }
    }
  }
  const toggle = (key: string, range = false) => {
    setAllMatching(false)
    setSelected((previous) =>
      selectConversation(
        conversations.map((c) => c.key),
        allMatching ? new Set(conversations.map((c) => c.key)) : previous,
        key,
        range ? selectionAnchor.current : undefined,
      ),
    )
    if (!range || !selectionAnchor.current) selectionAnchor.current = key
  }
  const toggleDraft = (key: string, range = false) => {
    if (!selectableDrafts.includes(key)) return
    const anchor = range ? draftAnchor.current : undefined
    setDraftSelected((previous) => selectConversation(selectableDrafts, previous, key, anchor))
    if (!anchor || !selectableDrafts.includes(anchor)) draftAnchor.current = key
  }
  const openDraft = async (item: DraftItem) => {
    if (openingDraft) return
    if (composer) return resumeComposer(item.kind !== 'local' || item.draft.id !== composer.id)
    setOpeningDraft(true)
    try {
      const draft = await draftForEditor(item, api, unlock)
      if (!draft) return
      if (draft.status === 'sending') {
        notify(
          '“' +
            (draft.subject || 'No subject') +
            '” is about to be sent. Undo it from its notification to make changes.',
          'info',
        )
        return
      }
      if (item.kind === 'server') {
        await localSaveDraft(draft)
        setFocused((key) => (key === item.key ? 'local:' + draft.id : key))
        void queryClient.invalidateQueries({ queryKey: ['drafts'] })
      }
      setComposerMode('writing')
      setComposer((current) => current ?? draft)
    } catch (e) {
      fail(e)
    } finally {
      setOpeningDraft(false)
    }
  }
  const commitDiscard = async (items: DraftItem[]) => {
    const failures: string[] = []
    const failedKeys: string[] = []
    for (const item of items) {
      try {
        if (item.kind === 'server')
          await api.deleteServerDraft(item.message.accountId, item.message.id)
        else {
          await api.deleteDraft(item.draft.id)
          await localDeleteDraft(item.draft.id)
        }
      } catch (e) {
        failures.push(friendlyError(e))
        failedKeys.push(...discardKeys(item))
      }
    }
    await refresh()
    setDiscarding((current) => {
      const next = new Set(current)
      for (const key of failedKeys) next.delete(key)
      return next
    })
    if (failures.length)
      notify(
        (failures.length > 1 ? failures.length + ' drafts' : 'A draft') +
          ' could not be deleted · ' +
          failures[0],
        'error',
      )
  }
  /** A draft filed in the open conversation, preferring the local copy the composer edits. */
  const threadDraft = (message: Message): DraftItem => {
    const local = drafts.data?.find(
      (d) => d.accountId === message.accountId && d.serverId === message.id,
    )
    return local
      ? { kind: 'local', key: 'local:' + local.id, draft: local }
      : { kind: 'server', key: 'server:' + scopeKey(message.accountId, message.id), message }
  }
  const discardDrafts = (keys: Iterable<string>) => {
    const chosen = new Set(keys)
    discardDraftItems(draftItems.filter((item) => chosen.has(item.key)))
  }
  const discardDraftItems = (candidates: DraftItem[]) => {
    const items = candidates.filter(deletable)
    if (!items.length) return
    if (composer && items.some((item) => item.kind === 'local' && item.draft.id === composer.id)) {
      notify('Discard the open draft from the composer.', 'info')
      return
    }
    setDiscarding((current) => new Set([...current, ...items.flatMap(discardKeys)]))
    setDraftSelected(new Set())
    // The deletion waits for its own toast: it is committed when the toast leaves, and undoing
    // replaces the toast in place, which drops the commit.
    const id = toasts.show({
      text: items.length > 1 ? items.length + ' drafts deleted' : 'Draft deleted',
      onUndo: () => {
        setDiscarding((current) => {
          const next = new Set(current)
          for (const item of items) for (const key of discardKeys(item)) next.delete(key)
          return next
        })
        toasts.show({ text: items.length > 1 ? 'Drafts restored' : 'Draft restored' }, id)
      },
      onClose: () => void commitDiscard(items),
    })
  }
  useEffect(() => {
    const media = matchMedia('(prefers-color-scheme: light)')
    const apply = () =>
      (document.documentElement.dataset.theme =
        settings.theme === 'system' ? (media.matches ? 'light' : 'dark') : settings.theme)
    apply()
    media.addEventListener('change', apply)
    return () => media.removeEventListener('change', apply)
  }, [settings.theme])
  useEffect(() => {
    localStorage.setItem('sidebar-collapsed', String(collapsed))
  }, [collapsed])
  useEffect(() => {
    setSearch(route.q || '')
  }, [route.q])
  useEffect(() => {
    const unread = mailboxCounts.unread
    document.title =
      (route.thread && thread.data?.at(-1)?.subject
        ? thread.data.at(-1)!.subject + ' · '
        : route.q
          ? 'Search · '
          : '') +
      (unread ? 'Inbox (' + unread.toLocaleString() + ') · ' : '') +
      'inlark'
  }, [route.thread, route.q, thread.data, mailboxCounts.unread])
  useEffect(() => {
    // Reopen where you left off: the same view, account and folder (not a stale conversation).
    try {
      localStorage.setItem(
        'last-location',
        JSON.stringify({ view: route.view, account: route.account, folder: route.folder }),
      )
    } catch {
      /* Remembering the location is a convenience only. */
    }
  }, [route.view, route.account, route.folder])
  useEffect(() => {
    const key = route.threadAccount + ':' + route.thread
    if (
      route.thread &&
      thread.data &&
      !skimming &&
      readerAccount?.status === 'connected' &&
      lastRead.current !== key
    ) {
      lastRead.current = key
      if (thread.data.some((m) => !m.keywords.$seen)) {
        const target = { accountId: readerAccount.id, threadId: route.thread }
        // In turn with the user's actions, which it must not overtake or undo. The service reports
        // the change, which reloads the list.
        void inOrder(() => api.mutate({ targets: [target], action: 'read' })).catch((e) => fail(e))
      }
    }
  }, [route.thread, route.threadAccount, thread.data, readerAccount?.status, skimming])
  useEffect(() => {
    const unsubscribe = api.onEvent((event) => {
      if (event.type === 'encryption') {
        if (event.locked) setComposer(undefined)
        void clearDecryptedCache().then(() => refresh())
        void queryClient.invalidateQueries({ queryKey: ['drafts'] })
        void queryClient.invalidateQueries({ queryKey: ['encryption'] })
      }
      if (event.type === 'changed') void refresh()
      if (event.type === 'accounts') {
        queryClient.setQueryData<Bootstrap>(
          ['bootstrap'],
          (old) => old && { ...old, accounts: event.accounts },
        )
        void refresh()
      }
      if (event.type === 'mailto') onMailto(event.url)
      if (event.type === 'open')
        go({ thread: event.threadId, threadAccount: event.accountId }, false)
      if (event.type === 'progress')
        setProgress(event.completed.toLocaleString() + ' of ' + event.total.toLocaleString())
      if (event.type === 'submissions')
        // A pushed list is newer than any fetch still in flight, so that fetch must not win.
        void queryClient
          .cancelQueries({ queryKey: ['submissions'] })
          .then(() =>
            queryClient.setQueryData<SubmissionSummary[]>(['submissions'], event.submissions),
          )
      if (event.type === 'update') setUpdateStatus(event.status)
    })
    if (boot.data) {
      void api
        .updateStatus()
        .then(setUpdateStatus)
        .catch(() => {})
      void api.ready().catch((e) => fail(e))
    }
    return unsubscribe
  }, [accounts, queryId, !!boot.data, composer])
  useEffect(() => {
    if (accounts.length && pendingMailto.current) {
      const url = pendingMailto.current
      pendingMailto.current = undefined
      setSettingsOpen(false)
      onMailto(url)
    }
  }, [accounts.length])
  useEffect(() => {
    // A held key stops skimming when any key is released or the window loses focus.
    if (!skimming) return
    const stop = () => setSkimming(false)
    window.addEventListener('keyup', stop)
    window.addEventListener('blur', stop)
    return () => {
      window.removeEventListener('keyup', stop)
      window.removeEventListener('blur', stop)
    }
  }, [skimming])
  const nearby = useMemo(() => {
    if (!route.thread || skimming) return []
    const index = conversations.findIndex(
      (c) => c.id === route.thread && c.accountId === route.threadAccount,
    )
    return [conversations[index - 1], conversations[index + 1]].filter(
      (c) => !!c && accounts.some((a) => a.id === c.accountId && a.status === 'connected'),
    )
  }, [route.thread, route.threadAccount, conversations, skimming, accounts])
  // Neighbors load ahead when they change, not again each time the list reloads.
  const nearbyKey = nearby.map((c) => c.key).join(' ')
  useEffect(() => {
    for (const c of nearby)
      void queryClient.prefetchQuery({
        queryKey: ['thread', c.accountId, c.id],
        queryFn: () => api.conversation(c.accountId, c.id, true),
        staleTime: 60_000,
      })
  }, [nearbyKey])
  /** Undoes one toast's action, reporting the outcome in that same toast. */
  const undo = async (target: LiveToast) => {
    if (target.onUndo) {
      target.onUndo()
      // A local undo usually reports itself; either way, it can't be undone twice.
      if (toasts.get(target.id) === target) toasts.show({ text: 'Undone.' }, target.id)
      return
    }
    toasts.show({ text: 'Undoing…', tone: 'progress' }, target.id)
    try {
      const result = await inOrder(() => api.undo(target.undoId!))
      toasts.show(undoOutcome(result, target.undoTotal), target.id)
      await refresh()
    } catch (e) {
      toasts.show({ text: friendlyError(e), tone: 'error' }, target.id)
    }
  }
  useEffect(() => {
    toasts.undoHandler = (target) => void undo(target)
  })
  /** `addAccount` goes straight to connecting another account. */
  const openSettings = (tab = 'general', addAccount = false) => {
    setSettingsTab(tab)
    setAddingAccount(addAccount)
    setSettingsOpen(true)
  }
  useEffect(() => {
    if (paletteOpen) noteFirstKey('commands')
  }, [paletteOpen])
  useEffect(() => {
    if (!arriving) return
    const timer = window.setTimeout(() => setArriving(false), 700)
    return () => window.clearTimeout(timer)
  }, [arriving])
  const focusSearch = () => {
    if (route.thread) back()
    setSearchOpen(true)
    requestAnimationFrame(() => searchInput.current?.select())
  }
  const latest = thread.data && replyTarget(thread.data)
  // The newest mailing-list message carries the sender's current unsubscribe address.
  const listMessage = thread.data && [...thread.data].reverse().find((m) => m.unsubscribe)
  const listKey = listMessage && scopeKey(listMessage.accountId, listMessage.id)
  const unsubscribeState: UnsubscribeState | undefined = listKey
    ? unsubscribes.get(listKey) || 'available'
    : undefined
  const unsubscribe = async () => {
    if (!listMessage || !listKey || unsubscribes.has(listKey)) return
    const mark = (state?: 'pending' | 'done') =>
      setUnsubscribes((current) => {
        const next = new Map(current)
        if (state) next.set(listKey, state)
        else next.delete(listKey)
        return next
      })
    const sender = listMessage.from[0]?.name || listMessage.from[0]?.email || 'this mailing list'
    mark('pending')
    try {
      const result = await api.unsubscribe(listMessage.accountId, listMessage.id)
      if (result.kind === 'done') {
        mark('done')
        notify('Unsubscribed from ' + sender)
        return
      }
      mark()
      if (result.kind === 'mailto' && result.url) onMailto(result.url)
      else notify('Finish unsubscribing in your browser', 'info')
    } catch (error) {
      mark()
      fail(error)
    }
  }
  const toggleStar = () =>
    void act(
      (route.thread ? threadMessages?.some((m) => m.keywords.$flagged) : selectionStarred)
        ? 'unstar'
        : 'star',
    )
  const hasTarget = !!route.thread || (view !== 'drafts' && (!!selected.size || !!focused))
  /** Opens a conversation the user picked, as opposed to one the reader moved on to by itself. */
  const openChosen = (c: Conversation) => {
    noteFirstKey('open')
    open(c)
  }
  const openFocused = () => {
    if (view === 'drafts') {
      const item = draftAtOffset(draftItems, focused, 0)
      if (item) {
        setFocused(item.key)
        void openDraft(item)
      }
      return
    }
    const c = conversations.find((c) => c.key === focused) || conversations[0]
    if (c && !route.thread) openChosen(c)
  }
  // In Drafts, the trash keys delete the selected drafts rather than moving conversations.
  const draftList = view === 'drafts' && !route.thread
  const trashKey = () => (draftList ? discardDrafts(draftSelected) : void act('trash'))
  const canTrash = !blocked && (draftList ? !!draftSelected.size : hasTarget)
  const canAct = !blocked && hasTarget
  const inList = !blocked && !route.thread
  const inThread = !blocked && !!route.thread && !!latest
  const inMailList = inList && view !== 'drafts'
  const toggleUnread = () =>
    setFilters((current) => ({ ...current, unread: current.unread ? undefined : true }))
  const toggleDensity = () =>
    setDensity((current) => (current === 'compact' ? 'comfortable' : 'compact'))
  const createFolder = () => setFolderDialog({ operation: 'create', accountId: route.account })
  // The open conversation's newest code or link once its bodies are read, else the row's.
  const readerAuth =
    route.thread && thread.data && !thread.isPlaceholderData
      ? [...thread.data].reverse().find((m) => m.authCandidate && !isDraft(m))
      : undefined
  const authRow = route.thread ? listed : conversations.find((c) => c.key === focused)
  const authTarget: { candidate: AuthValue; key: string } | undefined = readerAuth
    ? { candidate: readerAuth.authCandidate!, key: authKey(readerAuth.accountId, readerAuth.id) }
    : !(route.thread && thread.data && !thread.isPlaceholderData) && authRow?.auth?.candidate
      ? {
          candidate: authRow.auth.candidate,
          key: authKey(authRow.accountId, authRow.auth.messageId),
        }
      : undefined
  const applyAuth = async (candidate: AuthValue, key: string) => {
    if (await runAuth(candidate, key)) return
    notify(
      candidate.type === 'code'
        ? 'Couldn’t copy the code. Open the email to copy it manually.'
        : 'Couldn’t open this link.',
      'error',
    )
  }
  const authFromRow = (c: Conversation) => {
    if (c.auth?.candidate) void applyAuth(c.auth.candidate, authKey(c.accountId, c.auth.messageId))
  }
  const colorSwitch = useColorSwitch()
  useShortcutHandlers(
    shortcuts.bindings,
    {
      commandMenu: {
        run: () => setPaletteOpen((p) => !p),
        enabled: !composerActive,
        ignoreInputs: ignoreInputsForCommand,
      },
      settings: { run: () => openSettings(), ignoreInputs: ignoreInputsForCommand },
      toggleSidebar: { run: () => setCollapsed((c) => !c) },
      compose: { run: () => void compose() },
      search: { run: focusSearch },
      refresh: {
        run: () => void refresh(),
        enabled: true,
        // F5 must refresh mail instead of reloading the app even when search has focus.
        // Keep custom letter bindings quiet while typing; modifier chords remain available.
        ignoreInputs: (binding) =>
          !binding.every((chord) =>
            /(^|\+)(Mod|Ctrl|Control|Meta|Alt)\+|^(Shift\+)?F\d+$/.test(chord),
          ),
      },
      filter: { run: () => setFilterOpen(true), enabled: inMailList },
      toggleUnread: { run: toggleUnread, enabled: inMailList },
      toggleDensity: { run: toggleDensity, enabled: inMailList },
      createFolder: { run: createFolder, enabled: !blocked && !!accounts.length },
      next: { run: (event) => step(1, event?.repeat, true) },
      previous: { run: (event) => step(-1, event?.repeat, true) },
      open: { run: openFocused, enabled: inList, ignoreRepeat: true },
      authAction: {
        run: () => authTarget && void applyAuth(authTarget.candidate, authTarget.key),
        enabled: !blocked && !!authTarget,
      },
      back: {
        ignoreInputs: (binding) => !sameBinding(binding, ['Escape']),
        run: () => {
          if (route.thread) back()
          else if (draftSelected.size) setDraftSelected(new Set())
          else if (selected.size || allMatching) {
            setSelected(new Set())
            setAllMatching(false)
          } else if (searchOpen || route.q) {
            setSearch('')
            setSearchOpen(false)
            if (route.q) go({ q: undefined }, false)
          }
        },
      },
      select: {
        run: () => {
          if (focused) (draftList ? toggleDraft : toggle)(focused)
        },
        enabled: inList,
      },
      selectRange: {
        run: () => {
          if (focused) (draftList ? toggleDraft : toggle)(focused, true)
        },
        enabled: inList,
      },
      selectAll: {
        run: () => {
          if (view === 'drafts') return setDraftSelected(new Set(selectableDrafts))
          setSelected(new Set(conversations.map((c) => c.key)))
          setAllMatching(false)
        },
        enabled: inList,
      },
      // Each action can be taken without waiting for the last, so a held key does its action once,
      // not once for every conversation that slides into place.
      archive: { run: () => void act('archive'), enabled: canAct, ignoreRepeat: true },
      trash: { run: trashKey, enabled: canTrash, ignoreRepeat: true },
      spam: { run: () => void act('spam'), enabled: canAct, ignoreRepeat: true },
      notSpam: {
        run: () => void act('notSpam'),
        enabled: canAct && view !== 'drafts',
        ignoreRepeat: true,
      },
      restore: {
        run: () => void act('restore'),
        enabled: canAct && view !== 'drafts',
        ignoreRepeat: true,
      },
      shortcuts: { run: () => setHelp(true) },
      unread: { run: () => void act('unread'), enabled: canAct, ignoreRepeat: true },
      read: { run: () => void act('read'), enabled: canAct, ignoreRepeat: true },
      star: { run: toggleStar, enabled: canAct, ignoreRepeat: true },
      move: { run: () => openMove(targets), enabled: canAct && !allMatching },
      undo: { run: () => toasts.undo(), enabled: !blocked && !!undoTarget, ignoreRepeat: true },
      reply: { run: () => latest && void compose(latest), enabled: inThread },
      replyAll: { run: () => latest && void compose(latest, 'replyAll'), enabled: inThread },
      forward: { run: () => latest && void compose(latest, 'forward'), enabled: inThread },
      unsubscribe: {
        run: () => void unsubscribe(),
        enabled: !blocked && unsubscribeState === 'available',
      },
      messageColors: { run: () => colorSwitch?.toggle(), enabled: inThread && !!colorSwitch },
      goInbox: { run: () => go({ view: 'inbox' }) },
      goStarred: { run: () => go({ view: 'starred' }) },
      goSent: { run: () => go({ view: 'sent' }) },
      goDrafts: { run: () => go({ view: 'drafts' }) },
      goArchive: { run: () => go({ view: 'archive' }) },
      goSpam: { run: () => go({ view: 'junk' }) },
      goTrash: { run: () => go({ view: 'trash' }) },
      goAll: { run: () => go({ view: 'all' }) },
    },
    !blocked,
  )
  const suggestions = useMemo(() => {
    // People you hear from most come first; your own addresses never appear.
    const own = new Set(accounts.map((a) => a.email.toLowerCase()))
    const seen = new Map<string, { address: Address; count: number }>()
    for (const c of conversations)
      for (const m of c.messages)
        for (const address of [...m.from, ...m.to, ...m.cc]) {
          const key = address.email.toLowerCase()
          if (own.has(key)) continue
          const entry = seen.get(key)
          if (entry) {
            entry.count++
            if (!entry.address.name && address.name) entry.address = address
          } else seen.set(key, { address, count: 1 })
        }
    return [...seen.values()].sort((a, b) => b.count - a.count).map((entry) => entry.address)
  }, [conversations, accounts])
  const savePreferences = async (patch: Partial<typeof settings>) => {
    try {
      // The latest settings, in case this runs from a toast after other settings changed.
      const latest = queryClient.getQueryData<Bootstrap>(['bootstrap'])?.settings ?? settings
      const next = await api.settings({ ...latest, ...patch })
      queryClient.setQueryData<Bootstrap>(['bootstrap'], (old) => old && { ...old, settings: next })
      return true
    } catch (e) {
      fail(e)
      return false
    }
  }
  /**
   * Switching an email back to its white background now and then is expected. The third time it
   * happens with dark colours as the default, inlark asks once whether white should be the default.
   */
  const switchedToLight = () => {
    if (defaultColors(settings) !== 'dark' || !countLightSwitch()) return
    let id = 0
    const question: ToastInput = {
      text: 'Prefer light backgrounds for emails?',
      tone: 'info',
      sticky: true,
      action: { label: 'Make default', run: () => void makeDefault() },
    }
    // Each step is confirmed only once it's saved. A failed save brings back the step before,
    // so it can be tried again.
    const makeDefault = async () => {
      const previous = queryClient.getQueryData<Bootstrap>(['bootstrap'])?.settings.messageColors
      toasts.show({ text: 'Saving…', tone: 'progress' }, id)
      if (!(await savePreferences({ messageColors: 'light' })))
        return void toasts.show(question, id)
      // A new default applies to every email again, like changing it in Settings.
      clearColorOverrides()
      const confirmation: ToastInput = {
        text: 'Emails now use a light background.',
        onUndo: () => void restore(),
      }
      const restore = async () => {
        toasts.show({ text: 'Undoing…', tone: 'progress' }, id)
        if (!(await savePreferences({ messageColors: previous })))
          return void toasts.show(confirmation, id)
        clearColorOverrides()
        toasts.show({ text: 'Undone.' }, id)
      }
      toasts.show(confirmation, id)
    }
    id = toasts.show(question)
  }
  const title = currentFolder?.name || views.find((v) => v.id === view)?.title || 'All mail'
  const location: MailLocation = { view, account: route.account, folder: route.folder }
  // Named in the search field and when nothing matches, so the scope is never a surprise.
  const narrowed = !!route.folder || view !== 'all'
  const searchName = narrowed ? title : 'all mail'
  const wider = widerLocation(location, accounts.length)
  const searchWider = () => {
    if (!wider) return
    setDraftSelected(new Set())
    go({ view: wider.location.view, account: wider.location.account, folder: undefined }, false)
  }
  const filterLocations = locationOptions({
    location,
    views,
    accounts,
    boxesByAccount: mailboxCounts.boxesByAccount,
    currentLabel: title,
  })
  const commandTarget = view !== 'drafts' && (route.thread || selected.size || focused)
  const limited = (action: MailAction) => {
    const reason = commandTarget ? unavailable(action) : undefined
    return reason ? { disabled: true, description: reason } : {}
  }
  const conversationCommands: Command[] = commandTarget
    ? [
        {
          id: 'archive',
          label: 'Archive',
          icon: Archive,
          key: keys('archive'),
          run: () => void act('archive'),
          ...limited('archive'),
        },
        {
          id: 'trash',
          label: 'Move to trash',
          icon: Trash2,
          key: keys('trash'),
          keywords: 'delete',
          run: () => void act('trash'),
          ...limited('trash'),
        },
        {
          id: 'read',
          label: 'Mark as read',
          icon: MailOpen,
          key: keys('read'),
          run: () => void act('read'),
        },
        {
          id: 'unread',
          label: 'Mark as unread',
          icon: Mail,
          key: keys('unread'),
          run: () => void act('unread'),
        },
        {
          id: 'star',
          label: 'Star or unstar',
          icon: Star,
          key: keys('star'),
          keywords: 'flag favorite',
          run: toggleStar,
        },
        ...(!allMatching
          ? [
              {
                id: 'move',
                label: 'Move to folder…',
                icon: FolderInput,
                key: keys('move'),
                keywords: 'label file',
                run: () => openMove(targets),
                ...limited('move'),
              },
            ]
          : []),
        {
          id: 'spam',
          label: 'Mark as spam',
          icon: ShieldX,
          key: keys('spam'),
          keywords: 'junk',
          run: () => void act('spam'),
          ...limited('spam'),
        },
        {
          id: 'not-spam',
          label: 'Not spam',
          icon: ShieldCheck,
          key: keys('notSpam'),
          keywords: 'junk',
          run: () => void act('notSpam'),
          ...limited('notSpam'),
        },
        {
          id: 'restore',
          label: 'Restore to inbox',
          icon: Inbox,
          key: keys('restore'),
          keywords: 'recover unarchive',
          run: () => void act('restore'),
          ...limited('restore'),
        },
        ...(latest && route.thread
          ? [
              {
                id: 'reply',
                label: 'Reply',
                icon: Reply,
                key: keys('reply'),
                run: () => void compose(latest),
              },
              {
                id: 'reply-all',
                label: 'Reply all',
                icon: ReplyAll,
                key: keys('replyAll'),
                run: () => void compose(latest, 'replyAll'),
              },
              {
                id: 'forward',
                label: 'Forward',
                icon: Forward,
                key: keys('forward'),
                run: () => void compose(latest, 'forward'),
              },
            ]
          : []),
        ...(colorSwitch && route.thread
          ? [
              {
                id: 'message-colors',
                label: colorSwitch.dark ? 'Show with light background' : 'Show in dark colors',
                icon: colorSwitch.dark ? Sun : Moon,
                key: keys('messageColors'),
                keywords: 'dark mode light theme colors white background invert',
                run: colorSwitch.toggle,
              },
            ]
          : []),
        ...(unsubscribeState && unsubscribeState !== 'done'
          ? [
              {
                id: 'unsubscribe',
                label: 'Unsubscribe from mailing list',
                icon: MailMinus,
                key: keys('unsubscribe'),
                keywords: 'newsletter opt out stop',
                run: () => void unsubscribe(),
                ...(unsubscribeState === 'pending'
                  ? { disabled: true, description: 'Unsubscribing…' }
                  : {}),
              },
            ]
          : []),
      ].map((c) => ({
        ...c,
        group: route.thread ? 'Conversation' : selected.size > 1 ? 'Selection' : 'Conversation',
      }))
    : []
  const commands: Command[] = [
    ...heldSends.held.map((send) => ({
      id: 'send-now:' + send.draftId,
      group: 'Suggested',
      label: 'Send “' + (send.subject || 'No subject') + '” now',
      icon: Send,
      run: () => heldSends.sendNow(send),
    })),
    ...(undoTarget
      ? [
          {
            id: 'undo',
            group: 'Suggested',
            label: 'Undo “' + undoTarget.text + '”',
            icon: Undo2,
            key: keys('undo'),
            run: () => toasts.undo(undoTarget),
          },
        ]
      : []),
    ...(authTarget
      ? [
          {
            id: 'auth-action',
            group: 'Suggested',
            label: authCommandLabel(authTarget.candidate),
            description:
              authTarget.candidate.type === 'code'
                ? authTarget.candidate.value
                : 'Opens ' + linkHost(authTarget.candidate.value),
            icon: authTarget.candidate.type === 'code' ? Copy : ExternalLink,
            key: keys('authAction'),
            keywords: 'otp 2fa one-time password login sign in verify confirm reset link code',
            run: () => void applyAuth(authTarget.candidate, authTarget.key),
          },
        ]
      : []),
    ...conversationCommands,
    {
      id: 'compose',
      group: 'Mail',
      label: 'Compose a message',
      icon: PenLine,
      key: keys('compose'),
      keywords: 'new write email',
      run: () => void compose(),
    },
    {
      id: 'search-mail',
      group: 'Mail',
      label: 'Search ' + searchName,
      icon: Search,
      key: keys('search'),
      keywords: 'find mail',
      run: focusSearch,
    },
    {
      id: 'refresh',
      group: 'Mail',
      label: 'Check for new mail',
      icon: RefreshCw,
      key: keys('refresh'),
      keywords: 'refresh sync reload',
      run: () => void refresh(),
    },
    ...(view !== 'drafts' && !route.thread
      ? [
          {
            id: 'filter',
            group: 'Mail',
            label: 'Filter conversations…',
            icon: SlidersHorizontal,
            key: keys('filter'),
            run: () => setFilterOpen(true),
          },
          {
            id: 'unread-view',
            group: 'Mail',
            label: filters.unread ? 'Show all messages' : 'Show only unread messages',
            icon: Mail,
            key: keys('toggleUnread'),
            keywords: 'filter',
            run: toggleUnread,
          },
        ]
      : []),
    ...views.map((v) => ({
      id: 'view-' + v.id,
      group: 'Go to',
      label: v.title,
      icon: v.icon,
      key: v.shortcut && keys(v.shortcut),
      keywords: 'go open view ' + (v.id === 'junk' ? 'junk' : ''),
      run: () => go({ view: v.id }),
    })),
    {
      id: 'view-all',
      group: 'Go to',
      label: 'All mail',
      icon: Mail,
      key: keys('goAll'),
      keywords: 'go open view',
      run: () => go({ view: 'all' }),
    },
    ...(accounts.length > 1
      ? [
          {
            id: 'account-all',
            group: 'Accounts',
            label: 'All accounts',
            icon: Inbox,
            keywords: 'unified switch account',
            checked: !account,
            run: () => go({ view: 'inbox' }),
          },
          ...accounts.map((a) => ({
            id: 'account-' + a.id,
            group: 'Accounts',
            label: a.name,
            icon: Inbox,
            account: a,
            keywords: a.email + ' switch account',
            checked: account?.id === a.id,
            run: () => go({ view: 'inbox', account: a.id }),
          })),
        ]
      : []),
    ...folderRows(folderTree(boxes.data || []))
      .filter((row) => !row.box.role && row.box.rights.mayReadItems)
      .map((row) => ({
        id: 'folder-' + row.box.id,
        group: 'Folders',
        label: folderPath(row),
        icon: Folder,
        keywords: 'folder open go',
        run: () => go({ view: 'all', account: row.box.accountId, folder: row.box.id }),
      })),
    {
      id: 'folder-new',
      group: 'Folders',
      label: 'Create a folder…',
      icon: FolderPlus,
      key: keys('createFolder'),
      keywords: 'new folder',
      run: createFolder,
      disabled: !accounts.length,
    },
    ...(['dark', 'light', 'system'] as const).map((theme) => ({
      id: 'theme-' + theme,
      group: 'Preferences',
      label: { dark: 'Dark theme', light: 'Light theme', system: 'Match system theme' }[theme],
      icon: { dark: Moon, light: Sun, system: Monitor }[theme],
      keywords: 'appearance theme mode colour color',
      checked: settings.theme === theme,
      run: () => void savePreferences({ theme }),
    })),
    {
      id: 'density',
      group: 'Preferences',
      label: density === 'compact' ? 'Comfortable density' : 'Compact density',
      icon: Rows3,
      key: keys('toggleDensity'),
      keywords: 'display rows spacing list',
      run: toggleDensity,
    },
    {
      id: 'sidebar',
      group: 'Preferences',
      label: collapsed ? 'Expand sidebar' : 'Collapse sidebar',
      icon: collapsed ? PanelLeftOpen : PanelLeftClose,
      key: keys('toggleSidebar'),
      keywords: 'navigation panel hide show',
      run: () => setCollapsed(!collapsed),
    },
    {
      id: 'settings',
      group: 'Preferences',
      label: 'Settings',
      icon: SettingsIcon,
      key: keys('settings'),
      keywords: 'preferences options',
      run: () => openSettings(),
    },
    {
      id: 'accounts',
      group: 'Preferences',
      label: 'Manage accounts',
      icon: UserRound,
      keywords: 'add connect sign in',
      run: () => openSettings('accounts'),
    },
    {
      id: 'signatures',
      group: 'Preferences',
      label: 'Edit signatures',
      icon: PenLine,
      keywords: 'sign-off',
      run: () => openSettings('signatures'),
    },
    {
      id: 'encryption',
      group: 'Preferences',
      label: 'Encryption settings',
      icon: LockKeyhole,
      keywords: 'openpgp pgp gpg keys security privacy backup',
      run: () => openSettings('encryption'),
    },
    ...(encryption.data?.vault === 'unlocked'
      ? [
          {
            id: 'lock-keys',
            group: 'Preferences',
            label: 'Lock encryption keys',
            icon: Lock,
            keywords: 'vault openpgp security',
            run: () =>
              void lockVault()
                .then(() => notify('Encryption keys locked.'))
                .catch((e) => notify(friendlyError(e), 'error')),
          },
        ]
      : encryption.data?.vault === 'locked'
        ? [
            {
              id: 'unlock-keys',
              group: 'Preferences',
              label: 'Unlock encryption keys',
              icon: LockOpen,
              keywords: 'vault openpgp security',
              run: () => void unlock(),
            },
          ]
        : []),
    {
      id: 'shortcuts',
      group: 'Help',
      label: 'Keyboard shortcuts',
      icon: Keyboard,
      key: keys('shortcuts'),
      keywords: 'help keys hotkeys',
      run: () => setHelp(true),
    },
    ...(accounts.length
      ? [
          {
            id: 'first-keys',
            group: 'Help',
            label: 'Learn the essential shortcuts',
            icon: Keyboard,
            keywords: 'getting started intro introduction tutorial guide onboarding keys basics',
            run: () => {
              // The card lives in the sidebar, which may be collapsed.
              setCollapsed(false)
              updateFirstKeys(restartFirstKeys)
            },
          },
        ]
      : []),
    {
      id: 'shortcut-settings',
      group: 'Help',
      label: 'Customize keyboard shortcuts',
      icon: Keyboard,
      keywords: 'hotkeys keys bindings change edit',
      run: () => openSettings('shortcuts'),
    },
    {
      id: 'support',
      group: 'Help',
      label: 'Buy me a coffee',
      icon: Coffee,
      keywords: 'support donate donation sponsor tip thanks',
      run: () => void openSupportPage(),
    },
  ]
  const activeIndex = conversations.findIndex(
    (c) => c.id === route.thread && c.accountId === route.threadAccount,
  )
  const hasFilters = Object.values(filters).some(Boolean)
  // The Unread tab is a filter too, but an empty Unread list isn't a failed search.
  const hasSearchFilters = Object.entries(filters).some(([key, value]) => key !== 'unread' && value)
  /** Nothing is listed yet only because a first sync hasn't reached this view. */
  const arrivingMail =
    !conversations.length &&
    !mail.isLoading &&
    incomplete.length > 0 &&
    !route.q &&
    !hasFilters &&
    view !== 'drafts'
  const filterLabels: Record<string, string> = {
    from: 'From',
    to: 'To',
    subject: 'Subject',
    after: 'After',
    before: 'Before',
    hasAttachment: 'Has attachments',
  }
  const filterChips = Object.entries(filters).filter(([key, value]) => key !== 'unread' && value)
  // Picked days are stored as UTC midnight; reading them in UTC keeps the day that was chosen.
  const chipDate = (value: string) =>
    new Date(value).toLocaleDateString(undefined, {
      month: 'short',
      day: 'numeric',
      year: 'numeric',
      timeZone: 'UTC',
    })
  const selectedCount = allMatching ? total : selected.size
  const changeFolder = async (name: string) => {
    if (!folderDialog) return
    const accountId = folderDialog.accountId || folderDialog.folder?.accountId || folderAccountId
    try {
      await api.folder({
        accountId,
        operation: folderDialog.operation,
        id: folderDialog.folder?.id,
        name,
      })
      setFolderDialog(undefined)
      await refresh()
      if (
        folderDialog.operation === 'delete' &&
        route.account === accountId &&
        route.folder === folderDialog.folder?.id
      )
        go({ view: 'inbox', account: accountId })
      notify(
        'Folder ' +
          (folderDialog.operation === 'create'
            ? 'created'
            : folderDialog.operation === 'rename'
              ? 'renamed'
              : 'deleted') +
          '.',
      )
    } catch (e) {
      fail(e)
    }
  }
  /**
   * Toasts and dialogs, which the welcome screen needs as much as the mailbox does. The key keeps
   * them mounted when one gives way to the other, so an open dialog or a toast isn't lost.
   */
  const overlays = (
    <Fragment key="overlays">
      <Toaster />
      <AuthAnnouncer />
      <Suspense fallback={<ProgressToast text="Opening…" />}>
        {settingsOpen && (
          <SettingsPanel
            open={settingsOpen}
            composing={!!composer}
            onClose={() => setSettingsOpen(false)}
            bootstrap={bootstrap}
            onChange={(settings) =>
              queryClient.setQueryData(['bootstrap'], { ...bootstrap, settings })
            }
            notify={notify}
            initialTab={settingsTab}
            addAccount={addingAccount}
          />
        )}
      </Suspense>
      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        onSearch={(q) => {
          setSearchOpen(true)
          go({ q, view: 'all' })
        }}
        commands={commands}
      />
      <ShortcutDialog open={help} onClose={() => setHelp(false)} />
      {unlockDialog}
      <FilterDialog
        key={filterOpen ? 'filter-open' : 'filter-closed'}
        open={filterOpen}
        filters={filters}
        location={filterLocations.value}
        locations={filterLocations.options}
        onClose={() => setFilterOpen(false)}
        onApply={(next, place) => {
          setFilters(next)
          setFilterOpen(false)
          // Picking a folder moves the list there, so clearing the search later stays in it.
          if (
            place.view !== view ||
            place.account !== route.account ||
            place.folder !== route.folder
          )
            go({ view: place.view, account: place.account, folder: place.folder }, false)
        }}
      />
      <FolderDialog
        key={
          folderDialog
            ? 'folder-' + folderDialog.operation + ':' + (folderDialog.folder?.id || '')
            : 'folder-closed'
        }
        dialog={folderDialog}
        onClose={() => setFolderDialog(undefined)}
        onSave={(name) => void changeFolder(name)}
      />
      <MoveDialog
        targets={moveTargets}
        accounts={accounts}
        onClose={() => setMoveTargets(undefined)}
        onMove={(id) => {
          void act('move', moveTargets, id)
          setMoveTargets(undefined)
        }}
      />
      <ConfirmActionDialog
        action={confirmAction}
        count={allMatching ? total : targets.length}
        onClose={() => setConfirmAction(undefined)}
        onConfirm={(action) => {
          setConfirmAction(undefined)
          void act(action, undefined, undefined, true)
        }}
      />
    </Fragment>
  )
  if (firstRun)
    return (
      <div className="app-shell flex h-full min-w-0 bg-sidebar">
        {boot.data ? (
          <Welcome
            bootstrap={bootstrap}
            onTheme={(theme) => void savePreferences({ theme })}
            onSettings={() => openSettings()}
          />
        ) : (
          // Starting usually takes no time at all; only a slow start is worth mentioning.
          <div className="flex-1 flex animate-[fade-in_300ms_ease-out_500ms_both]">
            <EmptyState icon={Mail} title="Starting inlark">
              <Spinner />
            </EmptyState>
          </div>
        )}
        {overlays}
      </div>
    )
  return (
    <div
      ref={shell}
      onKeyDown={(event) => {
        // Enter activates a tabbed-to button, even when it also opens the focused conversation.
        if (
          event.key === 'Enter' &&
          !event.ctrlKey &&
          !event.metaKey &&
          !event.altKey &&
          !event.shiftKey &&
          event.target instanceof Element &&
          event.target.closest('button, a[href], [role="checkbox"]')
        )
          event.stopPropagation()
      }}
      className={cn(
        'app-shell flex h-full min-w-0 pt-[max(8px,var(--titlebar-height))] pb-2 pr-2 pl-0 bg-sidebar',
        '[--row-height:64px] [--rail:224px]',
        '[&.sidebar-collapsed]:[--rail:64px] [&.density-compact]:[--row-height:44px]',
        'max-[1100px]:[&:not(.sidebar-collapsed)]:[--rail:204px] max-[700px]:[&:not(.sidebar-collapsed)]:[--rail:188px]',
        collapsed && 'sidebar-collapsed',
        'density-' + density,
        // The window the welcome screen gives way to settles in instead of snapping into place.
        arriving &&
          '[&>.sidebar]:animate-[fade-in_480ms_ease-out_both] [&>.main-content]:animate-[rise-in_520ms_cubic-bezier(0.2,0.8,0.2,1)_both]',
      )}
    >
      <Sidebar
        accounts={accounts}
        boxesByAccount={mailboxCounts.boxesByAccount}
        route={route}
        view={view}
        draftCount={drafts.data?.filter((d) => !discarding.has('local:' + d.id)).length || 0}
        hasServerDrafts={mailboxCounts.drafts > 0}
        sendingIssues={pendingSends.length}
        unreadCount={mailboxCounts.unread}
        accountUnread={mailboxCounts.byAccount}
        collapsed={collapsed}
        onToggleCollapsed={() => setCollapsed(!collapsed)}
        onSearch={() => setPaletteOpen(true)}
        onCompose={() => void compose()}
        onNavigate={go}
        onSettings={(tab) =>
          tab === 'addAccount' ? openSettings('accounts', true) : openSettings(tab)
        }
        onShortcuts={() => setHelp(true)}
        onFolderAction={(operation, accountId, folder) =>
          setFolderDialog({ operation, accountId, folder })
        }
      />
      <main
        className={cn(
          'main-content @container/mail relative flex min-w-0 flex-1 flex-col overflow-hidden rounded-xl border border-border-strong bg-background shadow-[0_2px_8px_#0000000a]',
          '[--mail-gutter:28px] @max-[900px]/mail:[&>*]:[--mail-gutter:22px] @max-[680px]/mail:[&>*]:[--mail-gutter:20px]',
        )}
      >
        <UpdateNotice status={updateStatus} />
        {/* Keep the portal's tab stop before the mailbox so Tab can leave the editor. */}
        {composer && (
          <Suspense fallback={<ProgressToast text="Opening…" />}>
            {/* React focus events include the composer's portaled dialogs and menus. */}
            <div
              className="contents"
              onFocusCapture={(event) => {
                if (composerMode !== 'minimized')
                  setComposerMode(event.target.closest('.composer') ? 'writing' : 'popup')
              }}
              onBlurCapture={() => {
                if (composerMode !== 'minimized') setComposerMode('reading')
              }}
            >
              <Composer
                key={composer.id}
                initial={composer}
                container={shell}
                mode={composerMode}
                onModeChange={setComposerMode}
                suggestions={suggestions}
                accounts={accounts}
                settings={settings}
                onClose={() => setComposer(undefined)}
                onOpenAccounts={() => openSettings('accounts')}
                onOpenEncryption={() => openSettings('encryption')}
                notify={notify}
                onSaved={() => void queryClient.invalidateQueries({ queryKey: ['drafts'] })}
              />
            </div>
          </Suspense>
        )}
        {!boot.data ? (
          <EmptyState
            icon={Mail}
            title={boot.isError ? 'inlark couldn’t start' : 'Starting inlark'}
            description={boot.isError ? friendlyError(boot.error) : undefined}
          >
            {!boot.isError && <Spinner />}
          </EmptyState>
        ) : route.thread && readerAccount ? (
          thread.data ? (
            <Reader
              key={scopeKey(readerAccount.id, route.thread!)}
              messages={(threadMessages || thread.data).filter(
                (m) => !discarding.has('server:' + scopeKey(m.accountId, m.id)),
              )}
              view={view}
              backLabel={title}
              busy={busy}
              account={readerAccount}
              settings={settings}
              onBack={back}
              onPrevious={activeIndex > 0 ? () => step(-1) : undefined}
              onNext={
                activeIndex >= 0 &&
                (activeIndex < conversations.length - 1 || mail.hasNextPage) &&
                !mail.isFetchingNextPage
                  ? () => step(1)
                  : undefined
              }
              position={activeIndex >= 0 ? activeIndex + 1 + ' of ' + total.toLocaleString() : ''}
              loading={thread.isPlaceholderData}
              onAction={(action) => void act(action)}
              onMove={() => openMove(targets)}
              onReply={(message, kind) => void compose(message, kind)}
              onEditDraft={(message) => void openDraft(threadDraft(message))}
              onDiscardDraft={(message) => {
                const item = threadDraft(message)
                if (deletable(item)) discardDraftItems([item])
                else if (item.kind === 'server' || item.draft.locked)
                  notify('Unlock your encryption keys before deleting this draft.')
                else notify('Check this message’s delivery status before deleting the draft.')
              }}
              notify={notify}
              onMailto={onMailto}
              unsubscribe={unsubscribeState}
              onUnsubscribe={() => void unsubscribe()}
              onUnlock={() => void unlock()}
              onOpenEncryption={() => openSettings('encryption')}
              onSwitchedToLight={switchedToLight}
            />
          ) : (
            <EmptyState
              icon={thread.isError ? WifiOff : Mail}
              title={thread.isError ? 'This conversation is unavailable' : 'Opening conversation'}
              description={thread.isError ? friendlyError(thread.error) : undefined}
            >
              <div className="empty-actions flex flex-wrap justify-center gap-2">
                {thread.isError && (
                  <Button disabled={thread.isFetching} onClick={() => void thread.refetch()}>
                    Try again
                  </Button>
                )}
                <Button onClick={back}>Back to {title.toLowerCase()}</Button>
              </div>
            </EmptyState>
          )
        ) : (
          <>
            <div className="list-heading flex shrink-0 items-center gap-x-2 gap-y-3 px-(--mail-gutter) pt-4.5 pb-3.5 @max-[640px]/mail:flex-wrap">
              <div className="list-title min-w-0 flex-1">
                <div className="flex items-center gap-3">
                  <h1 className="flex min-w-0 items-center gap-2.5 text-[21px] font-semibold leading-8 tracking-[-0.55px] text-strong">
                    <span className="truncate" title={title}>
                      {title}
                    </span>
                    {loadingCount ? (
                      <span
                        aria-hidden="true"
                        className="h-5.5 w-9 shrink-0 rounded-md bg-strong/5"
                      />
                    ) : (
                      <span className="shrink-0 rounded-md bg-strong/5 px-1.75 text-[12px] leading-5.5 font-medium tracking-normal text-secondary tabular-nums">
                        {view === 'drafts'
                          ? draftTotal.toLocaleString()
                          : total.toLocaleString() + (incomplete.length ? '+' : '')}
                      </span>
                    )}
                  </h1>
                  <span className="h-4 w-px shrink-0 bg-border-strong" />
                  <Dropdown
                    trigger={
                      <button
                        className={cn(
                          'account-switcher -mx-1.5 inline-flex h-7.5 min-w-0 max-w-[48%] items-center gap-1.75 rounded-md px-1.5 text-[12px] text-secondary',
                          'hover:bg-hover hover:text-strong data-popup-open:bg-hover data-popup-open:text-strong',
                        )}
                        aria-label="Switch account"
                      >
                        {account && <AccountMark account={account} size={16} />}
                        <span className="truncate" title={account?.email}>
                          {account?.name || 'All accounts'}
                        </span>
                        <ChevronDown size={13} className="text-muted" />
                      </button>
                    }
                  >
                    <div className="account-menu [&_.menu-item]:min-h-12 [&_.menu-item]:gap-3 w-70 max-w-[calc(100vw_-_40px)] max-h-[min(420px,_65vh)] overflow-y-auto">
                      <div className="menu-label py-1.75 px-2.5 text-[11px] text-muted">
                        Mail accounts
                      </div>
                      <MenuItem onClick={() => go({ view, q: route.q })}>
                        <Inbox size={15} />
                        <span
                          className={cn(
                            'account-menu-label text-[13px] [&_strong]:block [&_strong]:overflow-hidden [&_strong]:text-ellipsis',
                            '[&_strong]:whitespace-nowrap [&_small]:block [&_small]:overflow-hidden [&_small]:text-ellipsis',
                            '[&_small]:whitespace-nowrap [&_strong]:font-medium [&_small]:text-muted [&_small]:text-[11px]',
                            '[&_small]:mt-[2px] flex-1 min-w-0',
                          )}
                        >
                          <strong>All accounts</strong>
                          <small>Unified inbox</small>
                        </span>
                        {!account && (
                          <Check size={14} className="account-menu-check text-primary" />
                        )}
                      </MenuItem>
                      <div className="account-menu-divider h-[1px] m-1.25 bg-border" />
                      {accounts.map((item) => (
                        <MenuItem
                          key={item.id}
                          onClick={() => go({ view, q: route.q, account: item.id })}
                        >
                          <AccountMark account={item} size={28} />
                          <span
                            className={cn(
                              'account-menu-label text-[13px] [&_strong]:block [&_strong]:overflow-hidden [&_strong]:text-ellipsis',
                              '[&_strong]:whitespace-nowrap [&_small]:block [&_small]:overflow-hidden [&_small]:text-ellipsis',
                              '[&_small]:whitespace-nowrap [&_strong]:font-medium [&_small]:text-muted [&_small]:text-[11px]',
                              '[&_small]:mt-[2px] flex-1 min-w-0',
                            )}
                          >
                            <strong>{item.name}</strong>
                            <small>{item.email}</small>
                          </span>
                          {item.id === account?.id && (
                            <Check size={14} className="account-menu-check text-primary" />
                          )}
                        </MenuItem>
                      ))}
                    </div>
                  </Dropdown>
                </div>
                {route.q && (
                  <p className="search-summary mt-1 flex min-w-0 items-baseline gap-1.5 text-[12px] text-muted">
                    <span className="min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">
                      Results for “{route.q}”
                    </span>
                    {wider && (
                      <>
                        <span className="text-faint" aria-hidden="true">
                          ·
                        </span>
                        <button
                          className="search-wider shrink-0 border-0 bg-none bg-transparent p-0 text-primary text-[12px] hover:underline"
                          onClick={searchWider}
                        >
                          {wider.label}
                        </button>
                      </>
                    )}
                  </p>
                )}
              </div>
              {searchOpen ? (
                <form
                  className={cn(
                    'mail-search flex h-8 w-[min(34cqw,440px)] items-center gap-2 rounded-lg border border-border-strong bg-surface pl-2.5 pr-0.5 text-muted',
                    'focus-within:border-primary-solid focus-within:ring-3 focus-within:ring-primary-tint',
                    '@max-[640px]/mail:order-last @max-[640px]/mail:w-full',
                  )}
                  onSubmit={(e) => {
                    e.preventDefault()
                    go({ q: search.trim() || undefined }, false)
                  }}
                >
                  <Search size={16} className="shrink-0" />
                  <input
                    ref={searchInput}
                    className="min-w-0 flex-1 border-0 bg-transparent p-0 text-[13px] focus-visible:outline-none"
                    placeholder={'Search ' + searchName}
                    aria-label={'Search ' + searchName}
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                  />
                  <kbd className="@max-[800px]/mail:hidden">Enter</kbd>
                  <IconButton
                    label="Clear search"
                    onClick={() => {
                      setSearch('')
                      setSearchOpen(false)
                      go({ q: undefined }, false)
                    }}
                  >
                    <X size={14} />
                  </IconButton>
                </form>
              ) : (
                <Button
                  variant="ghost"
                  className={cn(
                    'h-8 gap-2 border-border-strong bg-field px-2.5 font-normal [&:hover:not(:disabled)]:border-border-strong',
                    '@max-[640px]/mail:size-8 @max-[640px]/mail:border-transparent @max-[640px]/mail:bg-transparent',
                    '@max-[640px]/mail:[&>span]:hidden',
                  )}
                  aria-label={'Search ' + searchName}
                  title={'Search ' + searchName + (keys('search') ? ' · ' + keys('search') : '')}
                  onClick={focusSearch}
                >
                  <Search size={16} />
                  <span className="max-w-40 truncate">Search {searchName}</span>
                  <ShortcutHint id="search" className="ml-2 max-w-20 overflow-hidden" />
                </Button>
              )}
              <div className="list-heading-actions flex shrink-0 items-center gap-1">
                <IconButton
                  label="Refresh mail"
                  shortcut={keys('refresh')}
                  onClick={() => void refresh()}
                >
                  <RefreshCw
                    size={16}
                    className={cn(
                      mail.isFetching && !mail.isFetchingNextPage && 'spin animate-spin',
                    )}
                  />
                </IconButton>
                {view !== 'drafts' && (
                  <Dropdown
                    trigger={
                      <IconButton label="Display options">
                        <Rows3 size={16} />
                      </IconButton>
                    }
                  >
                    <div className="menu-label py-1.75 px-2.5 text-[11px] text-muted">
                      Message density
                    </div>
                    <MenuItem onClick={() => setDensity('comfortable')}>
                      <span className="menu-check w-3.75 inline-flex text-primary">
                        {density === 'comfortable' && <Check size={14} />}
                      </span>
                      Comfortable
                    </MenuItem>
                    <MenuItem onClick={() => setDensity('compact')}>
                      <span className="menu-check w-3.75 inline-flex text-primary">
                        {density === 'compact' && <Check size={14} />}
                      </span>
                      Compact
                    </MenuItem>
                  </Dropdown>
                )}
              </div>
            </div>
            {!!filterChips.length && (
              <div
                className="active-filters flex flex-wrap items-center gap-1.5 pb-2 px-(--mail-gutter)"
                aria-label="Active filters"
              >
                {filterChips.map(([key, value]) => (
                  <button
                    key={key}
                    className={cn(
                      'filter-chip [&_span]:overflow-hidden [&_span]:text-ellipsis [&_span]:whitespace-nowrap inline-flex items-center',
                      'gap-2 max-w-65 py-1 px-2 text-[11px] text-primary border border-solid border-primary/25 bg-primary-tint',
                      'rounded-sm',
                    )}
                    aria-label={'Remove ' + (filterLabels[key] || key) + ' filter'}
                    onClick={() => setFilters((current) => ({ ...current, [key]: undefined }))}
                  >
                    <span>
                      {filterLabels[key] || key}
                      {typeof value === 'string' &&
                        ': ' + (key === 'after' || key === 'before' ? chipDate(value) : value)}
                    </span>
                    <X size={12} />
                  </button>
                ))}
                <button
                  className="clear-filters border-0 bg-none bg-transparent text-muted text-[11px] py-1 px-2 hover:text-foreground"
                  onClick={() => setFilters({})}
                >
                  Clear all
                </button>
              </div>
            )}
            {view !== 'drafts' && (
              <div
                className={cn(
                  'list-toolbar flex h-10.5 shrink-0 items-center gap-4 border-b border-border-strong px-(--mail-gutter)',
                  '@max-[900px]/mail:gap-3',
                )}
              >
                <Checkbox
                  aria-label={selected.size ? 'Deselect all' : 'Select loaded conversations'}
                  checked={
                    allMatching ||
                    (conversations.length > 0 && selected.size === conversations.length)
                  }
                  indeterminate={
                    !allMatching && selected.size > 0 && selected.size < conversations.length
                  }
                  disabled={!conversations.length || busy}
                  onCheckedChange={() => {
                    setSelected(
                      selected.size ? new Set() : new Set(conversations.map((c) => c.key)),
                    )
                    setAllMatching(false)
                  }}
                />
                <div
                  className={cn(
                    'list-tabs flex gap-5 h-full [&_button]:bg-none [&_button]:bg-transparent [&_button]:border-0',
                    '[&_button]:border-b-2 [&_button]:border-solid [&_button]:border-b-transparent [&_button]:py-0',
                    '[&_button]:px-0.5 [&_button]:text-[12px] [&_button]:font-medium [&_button]:text-muted [&_button:hover]:text-foreground',
                    '[&_button.active]:text-strong [&_button.active]:border-b-primary [&_button]:focus-visible:-outline-offset-2',
                    '@max-[440px]/mail:gap-4',
                  )}
                >
                  <button
                    aria-pressed={!filters.unread}
                    className={cn(!filters.unread && 'active')}
                    onClick={() => setFilters((f) => ({ ...f, unread: undefined }))}
                  >
                    All messages
                  </button>
                  <button
                    aria-pressed={!!filters.unread}
                    className={cn(filters.unread && 'active')}
                    title={
                      'Show only unread conversations' +
                      (keys('toggleUnread') ? ' · ' + keys('toggleUnread') : '')
                    }
                    onClick={() => setFilters((f) => ({ ...f, unread: true }))}
                  >
                    Unread
                  </button>
                </div>
                <div className="list-toolbar-actions -mr-2 ml-auto">
                  <Button
                    variant="ghost"
                    size="small"
                    className={cn('text-[12px]', hasFilters && 'bg-primary-tint text-primary')}
                    title={'Filter conversations' + (keys('filter') ? ' · ' + keys('filter') : '')}
                    onClick={() => setFilterOpen(true)}
                  >
                    <SlidersHorizontal size={15} />
                    Filter
                    {hasFilters && (
                      <span className="filter-dot bg-primary w-1.25 h-1.25 rounded-full" />
                    )}
                  </Button>
                </div>
              </div>
            )}
            {!!selected.size && view !== 'drafts' && (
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
                    {selectedCount.toLocaleString()} selected
                  </span>
                  {!allMatching && total > selected.size && (
                    <button
                      className="border-0 bg-none bg-transparent text-primary text-[11px] p-0 text-left hover:underline"
                      disabled={busy}
                      onClick={() => setAllMatching(true)}
                    >
                      Select all {total.toLocaleString()}
                    </button>
                  )}
                </div>
                <span className="toolbar-divider w-[1px] h-4.25 bg-border-strong my-0 mx-1" />
                {offersAction(view, 'archive') && (
                  <HintIconButton
                    label="Archive selected"
                    shortcut={keys('archive')}
                    disabled={busy}
                    hint={unavailable('archive')}
                    onClick={() => void act('archive')}
                  >
                    <Archive size={16} />
                  </HintIconButton>
                )}
                <IconButton
                  label="Mark selected as read"
                  shortcut={keys('read')}
                  disabled={busy}
                  onClick={() => void act('read')}
                >
                  <MailOpen size={16} />
                </IconButton>
                {offersAction(view, 'trash') && (
                  <HintIconButton
                    label="Move selected to trash"
                    shortcut={keys('trash')}
                    disabled={busy}
                    hint={unavailable('trash')}
                    onClick={() => void act('trash')}
                  >
                    <Trash2 size={16} />
                  </HintIconButton>
                )}
                <Dropdown
                  trigger={
                    <Button
                      variant="ghost"
                      size="icon"
                      disabled={busy}
                      aria-label="More selection actions"
                    >
                      <MoreHorizontal size={16} />
                    </Button>
                  }
                >
                  <MenuItem onClick={() => void act('unread')}>
                    <Mail size={14} />
                    Mark as unread
                    <ShortcutHint id="unread" className="menu-shortcut ml-auto" />
                  </MenuItem>
                  <MenuItem onClick={() => void act(selectionStarred ? 'unstar' : 'star')}>
                    <Star size={14} />
                    {selectionStarred ? 'Remove star' : 'Star'}
                    <ShortcutHint id="star" className="menu-shortcut ml-auto" />
                  </MenuItem>
                  <MenuItem
                    onClick={() => openMove(targets)}
                    disabled={allMatching || !!unavailable('move')}
                  >
                    <FolderInput size={14} />
                    Move to folder
                    <ShortcutHint id="move" className="menu-shortcut ml-auto" />
                  </MenuItem>
                  {offersAction(view, 'spam') && (
                    <MenuItem onClick={() => void act('spam')} disabled={!!unavailable('spam')}>
                      <ShieldX size={14} />
                      Mark as spam
                      <ShortcutHint id="spam" className="menu-shortcut ml-auto" />
                    </MenuItem>
                  )}
                  {offersAction(view, 'notSpam') && (
                    <MenuItem
                      onClick={() => void act('notSpam')}
                      disabled={!!unavailable('notSpam')}
                    >
                      <ShieldCheck size={14} />
                      Not spam
                      <ShortcutHint id="notSpam" className="menu-shortcut ml-auto" />
                    </MenuItem>
                  )}
                  {offersAction(view, 'restore') && (
                    <MenuItem
                      onClick={() => void act('restore')}
                      disabled={!!unavailable('restore')}
                    >
                      <Inbox size={14} />
                      Restore to inbox
                      <ShortcutHint id="restore" className="menu-shortcut ml-auto" />
                    </MenuItem>
                  )}
                  {offersAction(view, 'destroy') && (
                    <MenuItem
                      danger
                      onClick={() => void act('destroy')}
                      disabled={!!unavailable('destroy')}
                    >
                      <Trash2 size={14} />
                      Delete permanently
                    </MenuItem>
                  )}
                  {[
                    ...new Set([
                      unavailable('move'),
                      offersAction(view, 'destroy') && unavailable('destroy'),
                    ]),
                  ]
                    .filter(Boolean)
                    .map((reason) => (
                      <p
                        className="menu-note max-w-60 mt-1 mb-0 mx-0 pt-1.75 pb-1.25 px-2.5 border-t border-solid border-t-border text-[11px] leading-[1.5] text-muted"
                        key={String(reason)}
                      >
                        {reason}
                      </p>
                    ))}
                </Dropdown>
                <span className="toolbar-divider w-[1px] h-4.25 bg-border-strong my-0 mx-1" />
                <IconButton
                  label="Clear selection"
                  shortcut={keys('back')}
                  disabled={busy}
                  onClick={() => {
                    setSelected(new Set())
                    setAllMatching(false)
                    listRef.current?.focus()
                  }}
                >
                  <X size={14} />
                </IconButton>
              </div>
            )}
            {view === 'drafts' && !!draftSelected.size && (
              <DraftSelectionBar
                count={draftSelected.size}
                total={selectableDrafts.length}
                onSelectAll={() => setDraftSelected(new Set(selectableDrafts))}
                onDelete={() => discardDrafts(draftSelected)}
                onClear={() => setDraftSelected(new Set())}
              />
            )}
            {(mail.isError || mail.data?.pages.some((p) => p.failedAccounts.length)) && (
              <div
                className={cn(
                  'connection-banner [&_button]:ml-auto [&_button]:border-0 [&_button]:bg-none [&_button]:bg-transparent',
                  '[&_button]:text-primary py-2.25 px-(--mail-gutter) text-[12px] flex items-center gap-2.25 text-secondary bg-primary-tint',
                )}
              >
                <WifiOff size={13} />
                {mail.isError
                  ? friendlyError(mail.error)
                  : 'Some accounts are unavailable. Showing mail from connected accounts.'}
                <button onClick={() => void refresh()}>Retry</button>
              </div>
            )}
            {!!incomplete.length && view !== 'drafts' && !arrivingMail && (
              <div
                className={cn(
                  'indexing-notice flex flex-wrap items-center justify-between gap-x-3.5 gap-y-1 px-(--mail-gutter) py-2',
                  'border-b border-border bg-primary/4 text-[11px] text-secondary [overflow-wrap:anywhere]',
                )}
                role="status"
              >
                <span>
                  Indexing {incomplete.map((a) => a.name).join(' and ')} · Older mail may be missing
                </span>
                {incomplete.length === 1 && incomplete[0].indexing && (
                  <IndexingMeter indexing={incomplete[0].indexing} label="Indexed" />
                )}
              </div>
            )}
            {view === 'drafts' ? (
              <div className="draft-list flex-1 overflow-auto">
                <SubmissionList
                  submissions={pendingSendsHere}
                  accounts={accounts}
                  onOpenDraft={reopenDraft}
                  notify={notify}
                />
                {!!pendingSendsHere.length && !!draftItems.length && (
                  <h2 className="draft-section-label flex h-9 items-center border-y border-border bg-field px-(--mail-gutter) text-[12px] font-medium text-secondary">
                    Drafts
                  </h2>
                )}
                <DraftRows
                  items={draftItems}
                  held={heldSends.held}
                  accounts={accounts}
                  selected={draftSelected}
                  focused={focused}
                  editing={openingDraft}
                  onFocus={setFocused}
                  onOpen={(item) => void openDraft(item)}
                  onSelect={toggleDraft}
                  onDelete={discardDrafts}
                />
                {mail.hasNextPage && (
                  <div className="load-more flex items-center justify-center gap-2 text-[12px] text-muted p-3.75">
                    <Button
                      disabled={mail.isFetchingNextPage}
                      onClick={() => void mail.fetchNextPage()}
                    >
                      {mail.isFetchingNextPage ? 'Loading…' : 'Load more server drafts'}
                    </Button>
                  </div>
                )}
                {!draftItems.length &&
                  !pendingSendsHere.length &&
                  !mail.isLoading &&
                  (route.q ? (
                    <EmptyState
                      {...emptyListState(view, {
                        searching: true,
                        unreadOnly: false,
                        scope: title,
                      })}
                    >
                      {wider && <Button onClick={searchWider}>{wider.label}</Button>}
                    </EmptyState>
                  ) : (
                    <EmptyState
                      icon={FileText}
                      title="No drafts"
                      description="Messages you start writing are saved here automatically."
                    >
                      <Button onClick={() => void compose()}>Write a message</Button>
                    </EmptyState>
                  ))}
              </div>
            ) : !conversations.length && mail.isLoading ? (
              <ConversationListSkeleton />
            ) : !conversations.length && !moreConversations ? (
              <EmptyState
                {...emptyListState(view, {
                  searching: !!route.q || hasSearchFilters,
                  unreadOnly: !!filters.unread,
                  scope: narrowed ? title : undefined,
                  syncing: arrivingMail
                    ? { names: incomplete.map((a) => a.name), only: accounts.length === 1 }
                    : undefined,
                  keys,
                })}
              >
                {arrivingMail && incomplete.length === 1 && !!incomplete[0].indexing?.total && (
                  <span className="text-[11px] text-muted">
                    <IndexingMeter indexing={incomplete[0].indexing} label="Indexed" />
                  </span>
                )}
                {(hasSearchFilters || (!!route.q && wider)) && (
                  <div className="empty-actions flex flex-wrap justify-center gap-2">
                    {wider && <Button onClick={searchWider}>{wider.label}</Button>}
                    {hasSearchFilters && (
                      <Button onClick={() => setFilters({})}>Clear filters</Button>
                    )}
                  </div>
                )}
                {view === 'inbox' &&
                  !route.q &&
                  !hasFilters &&
                  !arrivingMail &&
                  keys('compose') && (
                    <span className="empty-hint inline-flex items-center gap-2 text-[12px] text-faint">
                      <ShortcutHint id="compose" /> Write a message
                    </span>
                  )}
              </EmptyState>
            ) : (
              <ConversationList
                conversations={conversations}
                accounts={accounts}
                queryId={queryId}
                showAccount={!account}
                total={total}
                density={density}
                selected={selected}
                allMatching={allMatching}
                focused={focused}
                busy={busy}
                remoteImages={settings.remoteImages}
                view={view}
                hasNextPage={moreConversations}
                isFetchingNextPage={mail.isFetchingNextPage}
                listRef={listRef}
                handleRef={listHandle}
                offsets={offsets}
                onFetchNextPage={() => {
                  if (!mail.isFetching) void mail.fetchNextPage()
                }}
                onOpen={openChosen}
                onFocus={setFocused}
                onSelect={toggle}
                onAction={(action, conversation) =>
                  void act(action, [
                    { accountId: conversation.accountId, threadId: conversation.id },
                  ])
                }
                onAuth={authFromRow}
              />
            )}
            <footer
              className={cn(
                'list-footer flex min-h-9 shrink-0 items-center justify-between gap-4 border-t border-border-strong px-(--mail-gutter)',
                'text-[11px] text-muted [&>span]:flex [&>span]:items-center [&>span]:gap-2',
              )}
            >
              <span role="status">
                {busy || unanswered ? (
                  <>
                    <Spinner size={11} />
                    {progress || 'Updating…'}
                  </>
                ) : (
                  <>
                    <span
                      className={cn(
                        'connection-dot size-1.5 rounded-full bg-success inline-block shrink-0',
                        accounts.some((a) => a.status !== 'connected') &&
                          'connection-pending bg-danger',
                      )}
                    />
                    {accounts.every((a) => a.status === 'connected')
                      ? 'All accounts connected'
                      : accounts.filter((a) => a.status === 'connected').length +
                        ' of ' +
                        accounts.length +
                        ' connected'}
                  </>
                )}
              </span>
              <button
                className="footer-shortcuts flex min-w-0 items-center gap-4 py-1 hover:text-foreground [&>span]:items-center [&>span]:gap-1.5"
                onClick={() => setHelp(true)}
                aria-label="Show keyboard shortcuts"
              >
                <span className="flex @max-[800px]/mail:hidden">
                  <ShortcutHint id="next" />
                  <ShortcutHint id="previous" />
                  Navigate
                </span>
                <span className="flex @max-[800px]/mail:hidden">
                  <ShortcutHint id="open" />
                  Open
                </span>
                <span className="flex">
                  <ShortcutHint id="shortcuts" />
                  Shortcuts
                </span>
              </button>
            </footer>
          </>
        )}
      </main>
      {overlays}
    </div>
  )
}
