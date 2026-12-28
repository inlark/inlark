import { cn } from '@inlark/ui'
import { useEffect, useRef, useState, type RefObject } from 'react'
import { useQueries, useQuery } from '@tanstack/react-query'
import { useForm } from '@tanstack/react-form'
import { Dialog } from '@base-ui/react/dialog'
import { useEditor, useEditorState, EditorContent } from '@tiptap/react'
import StarterKit from '@tiptap/starter-kit'
import Placeholder from '@tiptap/extension-placeholder'
import {
  X,
  Send,
  SquarePen,
  Reply,
  Forward,
  Paperclip,
  Bold,
  Italic,
  BulletList,
  Link2,
  Trash2,
  Check,
  AlertCircle,
  Minus,
  ArrowUpRight,
  FileText,
  Lock,
} from '@inlark/ui/icons'
import { Modal, Button, IconButton, Select, Spinner } from '@inlark/ui'
import {
  friendlyError,
  identitySignature,
  isValidRecipientEmail as validAddress,
  type Address,
  type Account,
  type Draft,
  type Settings,
  type Identity,
} from '@inlark/core'
import { api, isDemo } from './api'
import { sendLimitWarning } from './send-limit'
import { localSaveDraft, localDeleteDraft } from './cache'
import { sentMessage, undoSendDelay } from './held-sends'
import { AccountMark } from './AccountMark'
import { composeField, RecipientField, type ChipSecurity } from './RecipientField'
import { recipientProblems, useEncryption } from './encryption-ui'
import { ContactKeyDialog, keysChanged, useUnlock } from './encryption-actions'
import { ProtectionBar, ProtectionMenu, type Protection } from './ComposerProtection'
import { formatBytes } from './mail-date'
import {
  bindingText,
  ignoreInputsForCommand,
  useShortcutHandlers,
  useShortcutText,
  useShortcuts,
} from './shortcuts'
import { SignatureNode } from './signature'
import { linkTarget } from './link-target'
import { SignatureParagraph, hasDraftContent, replaceSignature } from './composer-document'

/** One From choice: an account and one of its sending addresses. */
const senderKey = (accountId: string, identityId: string) => JSON.stringify([accountId, identityId])
/** The editor's own formatting keys, which follow the platform (⌘ on macOS, Ctrl elsewhere). */
const boldKeys = bindingText(['Mod+B'])
const italicKeys = bindingText(['Mod+I'])
const composeWarning = cn(
  'compose-warning flex shrink-0 items-center gap-2 bg-danger/8 px-6 py-2.5 text-[12px] text-danger',
  '[overflow-wrap:anywhere] [&>span]:flex-1 [&>.button]:shrink-0 [&>svg]:shrink-0',
)

/** What went wrong with a draft, in terms of what the user can do next. */
function draftProblem(draft: Draft): { text: string; detail?: string } | undefined {
  if (!draft.error) return undefined
  const detail = draft.error
  switch (draft.errorKind) {
    case 'conflict':
      return {
        text: 'This draft was changed in another app. Keep both to save your version as a separate draft.',
      }
    case 'outgoingAuthentication':
      return { text: 'The outgoing server rejected your login. Nothing was sent.', detail }
    case 'certificate':
      return {
        text: 'The server’s certificate couldn’t be verified. Nothing was sent; your draft is saved.',
        detail,
      }
    case 'connection':
      return {
        text: 'The server couldn’t be reached. Nothing was sent; your draft is saved.',
        detail,
      }
    case 'rejected':
      return {
        text: 'The server refused this message. Nothing was sent. Check the recipients and attachments, then try again.',
        detail,
      }
    default:
      return { text: detail }
  }
}

export type ComposerMode = 'writing' | 'reading' | 'popup' | 'minimized'

export function Composer({
  initial,
  container,
  mode,
  onModeChange,
  accounts,
  settings,
  suggestions,
  onClose,
  onOpenAccounts,
  onOpenEncryption,
  notify,
  onSaved,
}: {
  initial: Draft
  container: RefObject<HTMLElement | null>
  mode: ComposerMode
  onModeChange: (mode: ComposerMode) => void
  suggestions: Address[]
  accounts: Account[]
  settings: Settings
  onClose: () => void
  /** Opens Settings → Accounts, e.g. to sign in to the outgoing server again. */
  onOpenAccounts: () => void
  /** Opens Settings → Encryption, to set up or fix this address's key. */
  onOpenEncryption: () => void
  notify: (message: string, tone?: 'error' | 'info') => void
  onSaved: () => void
}) {
  const [downgradeMode, setDowngradeMode] = useState<'none' | 'sign' | undefined>()
  // Once someone picks a protection mode, the recommendation never overrides it.
  const encryptionChoice = useRef(initial.encryption !== undefined)
  const [unlock, unlockDialog] = useUnlock()
  const [reviewKey, setReviewKey] = useState<string>()
  const shortcuts = useShortcuts()
  const keys = useShortcutText()
  const sendShortcut = shortcuts.bindings.send[0]
  const [draft, setDraft] = useState(initial),
    [state, setState] = useState(
      initial.status === 'uncertain'
        ? 'Delivery unconfirmed'
        : initial.status === 'error'
          ? 'Saved locally · sync failed'
          : 'Saved on this device',
    ),
    [sending, setSending] = useState(false),
    [changingFrom, setChangingFrom] = useState(false),
    [showCc, setShowCc] = useState(initial.cc.length > 0 || initial.bcc.length > 0),
    [expanded, setExpanded] = useState(false),
    [linkOpen, setLinkOpen] = useState(false),
    [linkValue, setLinkValue] = useState(''),
    [linkError, setLinkError] = useState(''),
    [editingLink, setEditingLink] = useState(false),
    [discardOpen, setDiscardOpen] = useState(false)
  const latest = useRef(draft),
    sync = useRef<Promise<unknown>>(Promise.resolve()),
    persisted = useRef(!!initial.serverId || initial.status !== 'local'),
    alive = useRef(true)
  const account = accounts.find((a) => a.id === draft.accountId)!
  const senders = useQueries({
    queries: accounts.map((a) => ({
      queryKey: ['identities', a.id],
      queryFn: () => api.identities(a.id),
      enabled: a.id === draft.accountId || a.status === 'connected',
    })),
  })
  const identities = senders[accounts.indexOf(account)]
  const identity = identities?.data?.find((i) => i.id === draft.identityId)
  // The address was removed since this draft was written; never swap in another one silently.
  const senderMissing = !!identities?.data?.length && !identity
  const fromOptions = accounts.flatMap((a, index) => {
    const label = (email: string, name?: string) =>
      [accounts.length > 1 && a.name, name ? name + ' <' + email + '>' : email]
        .filter(Boolean)
        .join(' · ')
    // A draft saved on the server belongs to its account; only its address can change.
    const disabled = a.id !== draft.accountId && !!draft.serverId
    const list = senders[index]?.data
    if (!list?.length) {
      const identityId = a.id === draft.accountId ? draft.identityId : ''
      return [{ value: senderKey(a.id, identityId), label: label(a.email), disabled }]
    }
    return list.map((i) => ({
      value: senderKey(a.id, i.id),
      label: label(i.email, i.name),
      disabled,
    }))
  })
  if (senderMissing)
    fromOptions.unshift({
      value: senderKey(draft.accountId, draft.identityId),
      label: 'Choose an address to send from',
      disabled: true,
    })
  const signature = identity ? identitySignature(settings, identity) : undefined
  const vault = useEncryption()
  const recipientEmails = [...draft.to, ...draft.cc, ...draft.bcc].map((a) => a.email)
  const encryptionReady = useQuery({
    queryKey: ['recipient-encryption', draft.accountId, draft.identityId, recipientEmails],
    queryFn: () => api.encryptionReadiness(draft.accountId, draft.identityId, recipientEmails),
    enabled: !!draft.identityId && recipientEmails.every(validAddress),
    staleTime: 10000,
    retry: false,
  })
  const own = vault.data?.identities.find(
    (i) => i.accountId === draft.accountId && i.identityId === draft.identityId,
  )
  const ownKey = own && vault.data?.keys.find((k) => k.fingerprint === own.fingerprint)
  const protection: Protection = draft.encryption || 'none'
  const blocked =
    protection === 'encrypt'
      ? encryptionReady.data?.recipients.filter((r) => r.status !== 'ready') || []
      : []
  const chipSecurity = (address: Address): ChipSecurity | undefined => {
    if (protection !== 'encrypt' || !own?.enabled) return
    const recipient = encryptionReady.data?.recipients.find(
      (r) => r.email === address.email.trim().toLowerCase(),
    )
    if (!recipient) return
    return recipient.status === 'ready'
      ? { ready: true, label: recipient.confirmed ? 'Encrypted · verified key' : 'Encrypted' }
      : { ready: false, label: 'Can’t encrypt · ' + recipientProblems[recipient.status] }
  }
  const checking = draft.status === 'uncertain'
  const unavailable =
    sending ||
    changingFrom ||
    draft.status === 'sending' ||
    draft.status === 'sent' ||
    (draft.encryption === 'encrypt' && vault.data?.vault !== 'unlocked')
  // An unconfirmed message is read-only, but its delivery can still be checked.
  const locked = unavailable || checking
  const canSubmit = !unavailable && account.status === 'connected'
  const lockedRef = useRef(locked)
  lockedRef.current = locked
  // A failed send is kept apart from the draft, so a later autosave can't clear the explanation.
  const [sendError, setSendError] = useState<Pick<Draft, 'error' | 'errorKind'>>()
  const shown = sendError ? { ...draft, ...sendError } : draft
  const problem = draftProblem(shown)
  /** Said while writing, so a message that can't go out isn't finished first. */
  const tooLarge = sendLimitWarning(account, draft)
  const update = (patch: Partial<Draft>) => {
    setSendError(undefined)
    change(patch)
  }
  const change = (patch: Partial<Draft>) =>
    setDraft((current) => {
      if (['uncertain', 'sent'].includes(current.status)) return current
      const next = {
        ...current,
        ...patch,
        updatedAt: new Date().toISOString(),
        status: 'local' as const,
        error: undefined,
        errorKind: undefined,
      }
      latest.current = next
      return next
    })
  const form = useForm({ defaultValues: { subject: initial.subject } })
  const editor = useEditor({
    extensions: [
      StarterKit.configure({
        heading: false,
        codeBlock: false,
        horizontalRule: false,
        link: { openOnClick: false },
      }),
      Placeholder.configure({ placeholder: 'Write your message…' }),
      SignatureNode,
      SignatureParagraph,
    ],
    content:
      initial.html ||
      '<p>' +
        initial.text
          .replace(/&/g, '&amp;')
          .replace(/</g, '&lt;')
          .replace(/>/g, '&gt;')
          .replace(/\n/g, '<br/>') +
        '</p>',
    editorProps: {
      attributes: {
        class:
          "compose-editor [&[contenteditable='false']_.compose-signature-remove]:hidden min-h-45 outline-none text-[15px] leading-[1.8] text-foreground",
        'aria-label': 'Message body',
        spellcheck: 'true',
      },
    },
    onUpdate: ({ editor }) => update({ html: editor.getHTML(), text: editor.getText() }),
  })
  const formatting = useEditorState({
    editor,
    selector: ({ editor }) => ({
      bold: editor?.isActive('bold') || false,
      italic: editor?.isActive('italic') || false,
      bulletList: editor?.isActive('bulletList') || false,
      link: editor?.isActive('link') || false,
    }),
  })
  useEffect(() => {
    if (
      encryptionReady.data?.recommend &&
      !encryptionChoice.current &&
      latest.current.encryption !== 'encrypt'
    )
      update({ encryption: 'encrypt', earlierPlaintext: persisted.current })
  }, [encryptionReady.data?.recommend])
  useEffect(() => {
    const save = (event: Event) => {
      const tasks = (event as CustomEvent<Promise<unknown>[]>).detail
      tasks.push(
        (async () => {
          await sync.current
          if (shouldSave()) {
            await localSaveDraft(latest.current)
            await api.saveDraft(latest.current)
          }
        })(),
      )
    }
    window.addEventListener('inlark-before-lock', save)
    return () => window.removeEventListener('inlark-before-lock', save)
  }, [editor])
  useEffect(() => {
    // Locking for a send is not an edit, so it must not reset the draft or its error.
    editor?.setEditable(!locked, false)
  }, [editor, locked])
  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
    }
  }, [])
  const shouldSave = () =>
    persisted.current || (!!editor && hasDraftContent(latest.current, editor.getJSON(), signature))
  useEffect(() => {
    latest.current = draft
    if (['uncertain', 'sent', 'sending'].includes(draft.status)) return
    if (!editor || changingFrom) return
    if (!shouldSave()) {
      setState('Not saved')
      return
    }
    setState('Saving…')
    const localTimer = setTimeout(() => {
      persisted.current = true
      void localSaveDraft(latest.current)
        .then(() => api.saveDraft(latest.current))
        .then(() => {
          if (alive.current)
            setState((current) =>
              current === 'All changes saved' ? current : 'Saved on this device',
            )
          onSaved()
        })
        .catch((e) => {
          if (alive.current) setState('Could not save: ' + friendlyError(e))
        })
    }, 350)
    const serverTimer = setTimeout(() => {
      const captured = latest.current
      if (!captured.identityId || account.status !== 'connected') return
      sync.current = sync.current
        .then(() =>
          api.syncDraft({
            ...captured,
            serverId: latest.current.serverId,
            serverFingerprint: latest.current.serverFingerprint,
          }),
        )
        .then((saved) => {
          const result = saved as Draft
          if (!alive.current) return
          const current = latest.current
          const merged = {
            ...current,
            serverId: result.serverId || current.serverId,
            serverFingerprint: result.serverFingerprint || current.serverFingerprint,
            ...(current.updatedAt === captured.updatedAt
              ? { status: result.status, error: result.error, errorKind: result.errorKind }
              : {}),
          }
          latest.current = merged
          setDraft(merged)
          if (current.updatedAt === captured.updatedAt)
            setState(
              result.status === 'synced'
                ? 'All changes saved'
                : 'Saved locally · server sync failed',
            )
          void localSaveDraft(merged)
        })
        .catch(() => {
          if (alive.current) setState('Saved locally · waiting for connection')
        })
    }, 2200)
    return () => {
      clearTimeout(localTimer)
      clearTimeout(serverTimer)
    }
  }, [draft.updatedAt, editor, changingFrom, signature?.format, signature?.value])
  const close = async () => {
    if (changingFrom) return
    try {
      await sync.current
      if (shouldSave()) {
        await localSaveDraft(latest.current)
        await api.saveDraft(latest.current)
        onSaved()
      }
      onClose()
    } catch (e) {
      notify('Your draft could not be saved. ' + friendlyError(e), 'error')
    }
  }
  /** Changes how the message is protected; dropping encryption from decrypted content is confirmed. */
  const setProtection = (mode: Protection) => {
    encryptionChoice.current = true
    if (mode === protection) return
    if (mode !== 'encrypt' && (protection === 'encrypt' || draft.encryptionRequired))
      setDowngradeMode(mode)
    else
      update({
        encryption: mode,
        downgradeConfirmed: false,
        earlierPlaintext: mode === 'encrypt' && persisted.current,
      })
  }
  const readyToSend = () => {
    const fields = ['to', 'cc', 'bcc'] as const
    if (!fields.some((field) => latest.current[field].length)) {
      notify('Add a recipient before sending.', 'error')
      document.getElementById('compose-to')?.focus()
      return false
    }
    // Point at the address to fix; its chip is already marked in red.
    const field = fields.find((name) => latest.current[name].some((a) => !validAddress(a.email)))
    if (field) {
      const invalid = latest.current[field].find((a) => !validAddress(a.email))!
      notify('“' + (invalid.email || invalid.name) + '” isn’t a valid email address.', 'error')
      if (field === 'to') document.getElementById('compose-to')?.focus()
      else focusRecipient(field)
      return false
    }
    if (!latest.current.identityId || senderMissing) {
      notify('Choose the address to send this message from.', 'error')
      document.getElementById('compose-from')?.focus()
      return false
    }
    // Encryption is never dropped to send; the bar above the message explains what to fix.
    if (latest.current.encryption === 'encrypt' && encryptionReady.data) {
      if (!encryptionReady.data.senderReady) {
        notify('Encryption isn’t ready for this address. Fix it, or stop encrypting.', 'error')
        return false
      }
      if (blocked.length) {
        notify(
          'Can’t encrypt to ' +
            (blocked.length === 1 ? blocked[0].email : blocked.length + ' recipients') +
            '. Review their keys, or stop encrypting.',
          'error',
        )
        return false
      }
    }
    return true
  }
  const send = async () => {
    if (!canSubmit || (!checking && !readyToSend())) return
    setSending(true)
    setSendError(undefined)
    try {
      await sync.current
      const current = latest.current
      const checkOnly = checking || current.status === 'uncertain'
      if (!checkOnly) {
        await localSaveDraft(current)
        // With undo send on, the message waits in the main process and the composer closes now.
        if (undoSendDelay(settings) > 0) {
          await api.holdSend(current)
          onSaved()
          onClose()
          return
        }
      }
      const result = checkOnly ? await api.reconcile(current.id) : await api.send(current)
      if (result.status === 'sent' || result.status === 'partial') {
        notify(sentMessage(result))
        await localDeleteDraft(latest.current.id).catch(() =>
          notify('Message sent. The local draft cache could not be cleaned up.'),
        )
        onSaved()
        onClose()
      } else {
        notify(result.message, 'error')
        const uncertain = { ...latest.current, status: 'uncertain' as const }
        latest.current = uncertain
        setDraft(uncertain)
        await localSaveDraft(uncertain)
        setState('Delivery unconfirmed')
      }
    } catch (error) {
      notify(friendlyError(error), 'error')
      setState(checking ? 'Delivery unconfirmed' : 'Not sent · draft preserved')
      const stored = await api
        .drafts()
        .then((values) => values.find((d) => d.id === latest.current.id))
        .catch(() => undefined)
      // Validation or storage can fail before the latest edits reach the main process.
      // Only a delivery already underway or completed takes precedence over newer work.
      const saved =
        stored &&
        (['sent', 'sending', 'uncertain'].includes(stored.status) ||
          stored.updatedAt >= latest.current.updatedAt)
          ? stored
          : undefined
      if (saved?.status === 'sent') {
        notify('Delivery confirmed.')
        onSaved()
        onClose()
        return
      }
      if (saved?.status === 'uncertain') setState('Delivery unconfirmed')
      if (saved?.status !== 'uncertain')
        setSendError({
          error: saved?.error || friendlyError(error),
          errorKind: saved?.errorKind,
        })
      if (saved) {
        latest.current = saved
        setDraft(saved)
        await localSaveDraft(saved).catch(() => {})
      }
    } finally {
      setSending(false)
    }
  }
  const selectIdentity = (identity: Identity) => {
    if (!editor) return
    editor.commands.command(replaceSignature(identitySignature(settings, identity)))
    update({
      accountId: identity.accountId,
      identityId: identity.id,
      html: editor.getHTML(),
      text: editor.getText(),
    })
  }
  const selectAccount = async (accountId: string, identityId?: string) => {
    if (lockedRef.current || latest.current.serverId || accountId === latest.current.accountId)
      return
    setChangingFrom(true)
    try {
      const identities = await api.identities(accountId)
      await sync.current
      // A sync already underway may have bound the draft to its original account.
      if (!alive.current || latest.current.serverId) return
      if (!identities.length) throw new Error('This account has no permitted sending identities.')
      selectIdentity(identities.find((i) => i.id === identityId) || identities[0])
    } catch (error) {
      notify(friendlyError(error), 'error')
    } finally {
      if (alive.current) setChangingFrom(false)
    }
  }
  const attachFiles = async () => {
    try {
      const attachments = await api.stageAttachments(latest.current.encryption === 'encrypt')
      // The file picker can outlive the composer or a send. Never change a locked draft.
      if (!alive.current || lockedRef.current) return
      update({ attachments: [...latest.current.attachments, ...attachments] })
    } catch (error) {
      notify(friendlyError(error), 'error')
    }
  }
  const insertLink = () => {
    const href = linkTarget(linkValue)
    if (!href || !editor) {
      setLinkError('Enter a web address such as example.com, or an email address.')
      return
    }
    const chain = editor.chain().focus()
    // With nothing selected, the address itself becomes the link text, so the link is visible.
    if (editor.state.selection.empty && !editor.isActive('link'))
      chain.insertContent({
        type: 'text',
        text: linkValue.trim(),
        marks: [{ type: 'link', attrs: { href } }],
      })
    else chain.extendMarkRange('link').setLink({ href })
    chain.run()
    setLinkOpen(false)
  }
  const focusRecipient = (field: 'cc' | 'bcc') => {
    setShowCc(true)
    requestAnimationFrame(() => document.getElementById('compose-' + field)?.focus())
  }
  const active = mode === 'writing' && !linkOpen && !discardOpen
  const canEdit = active && !locked
  useShortcutHandlers(shortcuts.bindings, {
    // Composer commands deliberately work while writing; custom typing keys stay quiet.
    send: {
      ignoreInputs: ignoreInputsForCommand,
      run: () => void send(),
      enabled: active && canSubmit,
    },
    attachFiles: {
      run: () => void attachFiles(),
      enabled: canEdit,
      ignoreInputs: ignoreInputsForCommand,
    },
    showCc: {
      run: () => focusRecipient('cc'),
      enabled: canEdit,
      ignoreInputs: ignoreInputsForCommand,
    },
    showBcc: {
      run: () => focusRecipient('bcc'),
      enabled: canEdit,
      ignoreInputs: ignoreInputsForCommand,
    },
    expandComposer: {
      ignoreInputs: ignoreInputsForCommand,
      run: () => setExpanded((current) => !current),
      enabled: active,
    },
    saveClose: {
      ignoreInputs: ignoreInputsForCommand,
      run: () => void close(),
      enabled: active && !sending && !changingFrom,
    },
    discardDraft: {
      run: () => setDiscardOpen(true),
      enabled: canEdit,
      ignoreInputs: ignoreInputsForCommand,
    },
    toggleEncryption: {
      ignoreInputs: ignoreInputsForCommand,
      run: () => setProtection(protection === 'encrypt' ? 'none' : 'encrypt'),
      enabled: canEdit && !!own,
    },
  })
  const addressField = (name: 'to' | 'cc' | 'bcc', label: string) => (
    <RecipientField
      id={'compose-' + name}
      label={label}
      defaultValue={initial[name]}
      suggestions={suggestions}
      disabled={locked}
      autoFocus={name === 'to' && !initial.to.length}
      placeholder={name === 'to' ? 'Name or email address' : ''}
      onChange={(addresses) => update({ [name]: addresses })}
      security={chipSecurity}
    >
      {name === 'to' && !showCc && (
        <button
          type="button"
          className="compose-cc-toggle shrink-0 rounded-md px-2 py-1 text-[12px] text-secondary hover:bg-hover hover:text-strong"
          title={keys('showCc')}
          disabled={locked}
          onClick={(event) => {
            event.stopPropagation()
            focusRecipient('cc')
          }}
        >
          Cc / Bcc
        </button>
      )}
    </RecipientField>
  )
  const { title, icon: ComposeIcon } = initial.replyThreadId
    ? { title: 'Reply', icon: Reply }
    : /^fwd:/i.test(initial.subject)
      ? { title: 'Forward', icon: Forward }
      : { title: 'New message', icon: SquarePen }
  const saving = sending || state === 'Saving…'
  const saved = state === 'Saved on this device' || state === 'All changes saved'
  const draftStatus = sending
    ? draft.status === 'uncertain'
      ? 'Checking delivery…'
      : 'Sending…'
    : state
  const senderAddress = identity?.email ?? (senderMissing ? '' : account.email)
  return (
    <Dialog.Root
      open={mode !== 'minimized'}
      modal={false}
      disablePointerDismissal
      onOpenChange={(open, details) => {
        // Escape belongs to the reader, search or another dialog when focus is outside.
        if (details.reason === 'escape-key' && mode !== 'writing') {
          details.cancel()
          details.allowPropagation()
          return
        }
        if (!open && !sending && !changingFrom) void close()
      }}
    >
      {mode === 'minimized' && (
        <button
          className="order-last flex h-11 shrink-0 items-center gap-2.5 border-t border-border-strong bg-raised px-(--mail-gutter) text-[13px] font-medium text-strong hover:bg-hover focus-visible:-outline-offset-2"
          aria-label={'Restore composer: ' + (draft.subject || title)}
          onClick={() => onModeChange('writing')}
        >
          <ComposeIcon size={16} className="shrink-0 text-primary" />
          <span className="flex-1 truncate text-left">{draft.subject || title}</span>
          <span className="text-[12px] font-normal text-muted">Resume writing</span>
          <ArrowUpRight size={15} className="shrink-0 text-muted" />
        </button>
      )}
      {/* Keep the editor and recipient fields mounted while the mailbox has the full window. */}
      <Dialog.Portal container={container} className="contents" keepMounted>
        <Dialog.Popup
          className={cn(
            'composer flex shrink-0 flex-col overflow-y-auto rounded-xl border border-border-strong bg-surface',
            'transition-[opacity,transform,filter] duration-160 ease-[ease] data-starting-style:opacity-0',
            'data-nested-dialog-open:brightness-[0.62]',
            'data-starting-style:transform-[translateY(10px)_scale(0.99)] data-ending-style:opacity-0',
            'data-ending-style:transform-[translateY(10px)_scale(0.99)]',
            expanded
              ? 'composer-expanded fixed top-1/2 left-1/2 z-71 h-[85vh] w-[min(900px,_90vw)] transform-[translate(-50%,_-50%)] shadow-popup data-starting-style:transform-[translate(-50%,_-48%)_scale(0.99)] data-ending-style:transform-[translate(-50%,_-48%)_scale(0.99)]'
              : 'ml-2 w-[min(40vw,660px)] max-[1120px]:fixed max-[1120px]:right-4 max-[1120px]:bottom-4 max-[1120px]:z-71 max-[1120px]:h-[min(700px,_calc(100vh_-_48px_-_var(--titlebar-height)))] max-[1120px]:w-[min(520px,_55vw)] max-[1120px]:shadow-popup',
          )}
          initialFocus={() =>
            draft.to.length && draft.subject && !locked
              ? document.querySelector<HTMLElement>('.compose-editor')
              : document.getElementById(draft.to.length ? 'compose-subject' : 'compose-to')
          }
        >
          <Dialog.Title className="sr-only">Compose email</Dialog.Title>
          <div className="compose-heading flex h-12 shrink-0 items-center justify-between gap-5 border-b border-border bg-raised pl-6 pr-4 light:bg-sidebar">
            <span className="flex shrink-0 items-center gap-2.5 text-[14px] font-[550] tracking-[-0.2px] text-strong">
              <ComposeIcon size={17} className="text-primary" aria-hidden />
              {title}
            </span>
            <div className="flex min-w-0 items-center gap-1">
              <span
                className={cn(
                  'draft-state mr-2 flex min-w-0 items-center gap-1.5 text-[12px] text-muted [&>svg]:shrink-0',
                  !saving &&
                    !saved &&
                    state !== 'Not saved' &&
                    (state.startsWith('Saved locally') ? 'text-draft' : 'text-danger'),
                )}
                role="status"
              >
                {saving ? (
                  <Spinner size={13} />
                ) : state === 'Not saved' ? (
                  <FileText size={13} />
                ) : saved ? (
                  <Check size={13} className="text-success" />
                ) : (
                  <AlertCircle size={13} />
                )}
                <span className="truncate" title={draftStatus}>
                  {draftStatus}
                </span>
              </span>
              <IconButton label="Minimize composer" onClick={() => onModeChange('minimized')}>
                <Minus size={16} />
              </IconButton>
              <IconButton
                label={expanded ? 'Restore composer size' : 'Expand composer'}
                shortcut={keys('expandComposer')}
                onClick={() => setExpanded(!expanded)}
              >
                <ArrowUpRight size={16} className={cn(expanded && 'rotate-180')} />
              </IconButton>
              <Dialog.Close
                render={
                  <Button
                    variant="ghost"
                    size="icon"
                    aria-label="Save and close"
                    title={keys('saveClose')}
                    disabled={sending || changingFrom}
                  />
                }
              >
                <X size={15} />
              </Dialog.Close>
            </div>
          </div>
          <div className="compose-addresses shrink-0 px-6 pt-0.5">
            <div className={composeField}>
              <label htmlFor="compose-from">From</label>
              <div className="relative min-w-0 flex-1" title={senderAddress}>
                <Select
                  id="compose-from"
                  className={cn(
                    'h-8 border-0 bg-transparent pl-6 pr-1 text-[13px] [&:hover:not([data-disabled])]:bg-hover',
                    senderMissing && 'pl-0 text-danger',
                  )}
                  value={senderKey(draft.accountId, draft.identityId)}
                  disabled={locked}
                  options={fromOptions}
                  onValueChange={(value) => {
                    const [accountId, identityId] = JSON.parse(value) as [string, string]
                    if (accountId !== draft.accountId)
                      return void selectAccount(accountId, identityId)
                    const identity = identities?.data?.find((i) => i.id === identityId)
                    if (identity) selectIdentity(identity)
                  }}
                />
                {!senderMissing && (
                  <AccountMark
                    account={account}
                    className="pointer-events-none absolute left-0 top-1/2 -translate-y-1/2"
                  />
                )}
              </div>
            </div>
            {addressField('to', 'To')}
            {showCc && (
              <>
                {addressField('cc', 'Cc')}
                {addressField('bcc', 'Bcc')}
              </>
            )}
            <form.Field name="subject">
              {(field) => (
                <div className={cn(composeField, 'compose-subject')}>
                  <label htmlFor="compose-subject">Subject</label>
                  <input
                    className="min-w-0 flex-1 py-1.75 text-[14px] font-medium text-strong"
                    disabled={locked}
                    id="compose-subject"
                    value={field.state.value}
                    onChange={(e) => {
                      field.handleChange(e.target.value)
                      update({ subject: e.target.value })
                    }}
                  />
                </div>
              )}
            </form.Field>
          </div>
          <ProtectionBar
            mode={protection}
            vault={vault.data?.vault}
            own={own}
            ownKeyProblem={ownKey && !ownKey.usable ? ownKey.problem || 'unusable' : undefined}
            email={identity?.email || account.email}
            recipients={recipientEmails.length}
            readiness={encryptionReady}
            blocked={blocked}
            nameOf={(email) =>
              [...draft.to, ...draft.cc, ...draft.bcc].find(
                (a) => a.email.trim().toLowerCase() === email,
              )?.name || email
            }
            earlierPlaintext={!!draft.earlierPlaintext}
            onUnlock={() => void unlock()}
            onSetUp={onOpenEncryption}
            onTurnOn={() =>
              own &&
              void api
                .setEncryptionPreference(own.accountId, own.identityId, true, own.prefer)
                .then(keysChanged)
                .catch((e) => notify(friendlyError(e), 'error'))
            }
            onReview={setReviewKey}
            onStop={() => setProtection('none')}
          />
          <Modal
            open={!!downgradeMode}
            onOpenChange={(open) => {
              if (!open) setDowngradeMode(undefined)
            }}
            title={downgradeMode === 'sign' ? 'Sign without encrypting?' : 'Stop encrypting?'}
            description={
              (draft.encryptionRequired
                ? 'This message includes content from encrypted mail. '
                : '') +
              'Its text and attachments will be saved and sent as readable mail that mail servers can read. Encrypted copies already saved are kept.'
            }
          >
            <div className="modal-actions flex justify-end gap-2 mt-6">
              <Button onClick={() => setDowngradeMode(undefined)}>Keep encrypting</Button>
              <Button
                variant="danger"
                onClick={() => {
                  update({
                    encryption: downgradeMode!,
                    encryptionRequired: true,
                    downgradeConfirmed: true,
                  })
                  setDowngradeMode(undefined)
                }}
              >
                {downgradeMode === 'sign' ? 'Sign only' : 'Don’t encrypt'}
              </Button>
            </div>
          </Modal>
          <div className="compose-body min-h-24 flex-1 overflow-auto px-6 py-5">
            <EditorContent editor={editor} />
            {draft.attachments.length > 0 && (
              <div className="compose-attachments flex gap-1.75 flex-wrap mt-3.75">
                {draft.attachments.map((a) => (
                  <div
                    className={cn(
                      'compose-attachment flex max-w-full items-center gap-2 rounded-lg border border-border-strong bg-field',
                      'py-1.5 pl-2.5 pr-1.5 text-[12px]',
                    )}
                    key={a.id}
                  >
                    <FileText size={15} className="shrink-0 text-primary" />
                    <span className="truncate" title={a.name}>
                      {a.name}
                    </span>
                    <small className="shrink-0 text-[11px] text-muted">{formatBytes(a.size)}</small>
                    <button
                      className="grid size-5 shrink-0 place-items-center rounded text-muted hover:bg-hover hover:text-strong"
                      disabled={locked}
                      aria-label={'Remove ' + a.name}
                      onClick={() =>
                        update({
                          attachments: latest.current.attachments.filter(
                            (item) => item.id !== a.id,
                          ),
                        })
                      }
                    >
                      <X size={12} />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
          {problem && draft.status !== 'uncertain' && (
            <div className={composeWarning} role="status">
              <AlertCircle size={15} />
              <span>
                {problem.text}
                {problem.detail && problem.detail !== problem.text && (
                  <small className="compose-warning-detail block mt-[2px] text-[11px] text-muted">
                    {problem.detail}
                  </small>
                )}
              </span>
              {(shown.errorKind === 'conflict' || shown.error?.includes('another client')) && (
                <Button
                  size="small"
                  onClick={() => update({ serverId: undefined, serverFingerprint: undefined })}
                >
                  Keep both versions
                </Button>
              )}
              {(shown.errorKind === 'outgoingAuthentication' ||
                shown.errorKind === 'certificate') && (
                <Button
                  size="small"
                  onClick={async () => {
                    await close()
                    onOpenAccounts()
                  }}
                >
                  Account settings
                </Button>
              )}
            </div>
          )}
          {draft.status === 'uncertain' && (
            <div className={composeWarning}>
              <AlertCircle size={15} />
              The server may have accepted this message. Check delivery to avoid sending it twice.
            </div>
          )}
          {tooLarge && !problem && draft.status !== 'uncertain' && (
            <div
              className={cn(composeWarning, 'items-start leading-[1.6] [&>svg]:mt-[1px]')}
              role="status"
            >
              <AlertCircle size={15} />
              <span>{tooLarge}</span>
            </div>
          )}
          <fieldset
            className={cn(
              'compose-format flex min-w-0 shrink-0 items-center gap-1 border-t border-border px-4.5 py-2 disabled:opacity-50',
              '[&_.button-icon]:size-8 [&_.button-icon[aria-pressed=true]]:bg-selected [&_.button-icon[aria-pressed=true]]:text-primary',
            )}
            disabled={locked}
          >
            <IconButton
              label="Bold"
              shortcut={boldKeys}
              onClick={() => editor?.chain().focus().toggleBold().run()}
              aria-pressed={formatting?.bold || false}
            >
              <Bold size={16} />
            </IconButton>
            <IconButton
              label="Italic"
              aria-pressed={formatting?.italic || false}
              shortcut={italicKeys}
              onClick={() => editor?.chain().focus().toggleItalic().run()}
            >
              <Italic size={16} />
            </IconButton>
            <IconButton
              label="Bulleted list"
              aria-pressed={formatting?.bulletList || false}
              onClick={() => editor?.chain().focus().toggleBulletList().run()}
            >
              <BulletList size={17} />
            </IconButton>
            <IconButton
              label={formatting?.link ? 'Edit link' : 'Add link'}
              aria-pressed={formatting?.link || false}
              onClick={() => {
                const href: string = editor?.getAttributes('link').href || ''
                setEditingLink(!!href)
                setLinkValue(href.replace(/^mailto:/i, ''))
                setLinkError('')
                setLinkOpen(true)
              }}
            >
              <Link2 size={17} />
            </IconButton>
            <span className="toolbar-divider w-[1px] h-4.25 bg-border-strong my-0 mx-1" />
            <IconButton
              label="Attach files"
              shortcut={keys('attachFiles')}
              onClick={() => void attachFiles()}
            >
              <Paperclip size={17} />
            </IconButton>
            {(own || protection !== 'none') && (
              <ProtectionMenu
                mode={protection}
                shortcut={own ? keys('toggleEncryption') : undefined}
                onChange={setProtection}
                onSettings={onOpenEncryption}
              />
            )}
          </fieldset>
          <div className="compose-footer flex shrink-0 items-center gap-2.5 border-t border-border bg-background px-5 py-3 light:bg-sidebar">
            <Button
              variant="primary"
              className="min-h-9 gap-2 px-3.5 text-[13px]"
              onClick={() => void send()}
              disabled={!canSubmit}
            >
              {sending ? (
                <Spinner size={14} />
              ) : protection === 'encrypt' && draft.status !== 'uncertain' ? (
                <Lock size={15} />
              ) : (
                <Send size={15} />
              )}{' '}
              {sending
                ? draft.status === 'uncertain'
                  ? 'Checking delivery…'
                  : 'Sending…'
                : draft.status === 'uncertain'
                  ? 'Check delivery'
                  : isDemo
                    ? 'Simulate send'
                    : protection === 'encrypt'
                      ? 'Send encrypted'
                      : protection === 'sign'
                        ? 'Send signed'
                        : 'Send message'}
              {sendShortcut && (
                <span className="send-shortcut ml-1.5 border-l border-white/25 pl-3 text-[11px] text-white/85">
                  {bindingText(sendShortcut)}
                </span>
              )}
            </Button>
            <span
              className="compose-account flex-1 truncate text-right text-[12px] text-muted"
              title={senderAddress}
            >
              {senderAddress}
            </span>
            <IconButton
              label="Discard draft"
              className="[&:hover:not(:disabled)]:bg-danger/10 [&:hover:not(:disabled)]:text-danger"
              shortcut={keys('discardDraft')}
              onClick={() => setDiscardOpen(true)}
              disabled={locked}
            >
              <Trash2 size={17} />
            </IconButton>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
      <ContactKeyDialog email={reviewKey} onClose={() => setReviewKey(undefined)} />
      {unlockDialog}
      <Modal
        open={discardOpen}
        onOpenChange={setDiscardOpen}
        title="Discard this draft?"
        description="This deletes the saved draft and its attachments."
      >
        <div
          className={cn(
            'modal-actions flex justify-end gap-2 mt-6 [&>.modal-action-start]:mr-auto [&>.modal-action-start]:-ml-2.5',
            '[&>.modal-action-start]:text-muted [&>.modal-action-start:hover:not(:disabled)]:text-danger',
          )}
        >
          <Button onClick={() => setDiscardOpen(false)}>Keep writing</Button>
          <Button
            variant="danger"
            onClick={async () => {
              try {
                await sync.current
                await api.deleteDraft(draft.id)
                await localDeleteDraft(draft.id)
                onSaved()
                onClose()
              } catch (e) {
                notify(friendlyError(e), 'error')
              }
            }}
          >
            Discard draft
          </Button>
        </div>
      </Modal>
      <Modal
        open={linkOpen}
        onOpenChange={setLinkOpen}
        title={editingLink ? 'Edit link' : 'Add a link'}
      >
        <form
          onSubmit={(event) => {
            event.preventDefault()
            insertLink()
          }}
        >
          <label className="modal-field [&_input]:mt-1.5">
            Web or email address
            <input
              autoFocus
              value={linkValue}
              placeholder="example.com"
              spellCheck={false}
              aria-invalid={!!linkError || undefined}
              aria-describedby={linkError ? 'compose-link-error' : undefined}
              onChange={(e) => {
                setLinkValue(e.target.value)
                setLinkError('')
              }}
            />
          </label>
          {linkError && (
            <span
              className="field-error block mt-1.25 text-[11px] text-danger"
              id="compose-link-error"
              role="alert"
            >
              {linkError}
            </span>
          )}
          <div
            className={cn(
              'modal-actions flex justify-end gap-2 mt-6 [&>.modal-action-start]:mr-auto [&>.modal-action-start]:-ml-2.5',
              '[&>.modal-action-start]:text-muted [&>.modal-action-start:hover:not(:disabled)]:text-danger',
            )}
          >
            {editingLink && (
              <Button
                variant="ghost"
                className="modal-action-start"
                onClick={() => {
                  editor?.chain().focus().extendMarkRange('link').unsetLink().run()
                  setLinkOpen(false)
                }}
              >
                Remove link
              </Button>
            )}
            <Button onClick={() => setLinkOpen(false)}>Cancel</Button>
            <Button variant="primary" type="submit">
              {editingLink ? 'Update link' : 'Insert link'}
            </Button>
          </div>
        </form>
      </Modal>
    </Dialog.Root>
  )
}
