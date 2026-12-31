import { cn } from '@inlark/ui'
import { useEffect, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { AlertCircle, BadgeCheck, Plus, RefreshCw } from '@inlark/ui/icons'
import { Button, Modal, Spinner } from '@inlark/ui'
import { friendlyError, type EncryptionKeySummary, type EncryptionStatus } from '@inlark/core'
import { api } from './api'
import { queryClient } from './cache'
import {
  Callout,
  FingerprintBlock,
  FormError,
  KeyBadge,
  PasswordField,
  keyProblems,
  keySources,
  modalActions,
  shortFingerprint,
  useEncryption,
} from './encryption-ui'
import { AddContactKey } from './AddContactKey'

function UnlockDialog({
  open,
  initialError,
  onDone,
}: {
  open: boolean
  initialError?: string
  onDone: (unlocked: boolean) => void
}) {
  const status = useEncryption()
  const [password, setPassword] = useState('')
  const [error, setError] = useState(initialError || '')
  const [busy, setBusy] = useState(false)
  const passwordMode = status.data?.protection === 'password'
  return (
    <Modal
      open={open}
      onOpenChange={(value) => {
        if (!value && !busy) onDone(false)
      }}
      title="Unlock your encryption keys"
      description={
        passwordMode
          ? 'Enter your vault password to read encrypted mail and keep writing encrypted drafts.'
          : 'inlark couldn’t open your keys with the system keyring. Make sure it’s unlocked, then try again.'
      }
      className="w-[min(440px,_calc(100vw_-_40px))]"
    >
      <form
        onSubmit={async (e) => {
          e.preventDefault()
          if (passwordMode && !password) {
            setError('Enter your vault password.')
            return
          }
          setBusy(true)
          setError('')
          try {
            queryClient.setQueryData(
              ['encryption'],
              await api.unlockEncryption(passwordMode ? password : undefined),
            )
            onDone(true)
          } catch (e) {
            setError(
              passwordMode && /authenticat|decrypt|password/i.test(friendlyError(e))
                ? 'That password didn’t work. Check it and try again.'
                : friendlyError(e),
            )
          } finally {
            setBusy(false)
          }
        }}
      >
        {passwordMode && (
          <PasswordField
            label="Vault password"
            value={password}
            autoFocus
            autoComplete="current-password"
            onChange={(value) => {
              setPassword(value)
              setError('')
            }}
          />
        )}
        {error && <FormError>{error}</FormError>}
        <div className={modalActions}>
          <Button onClick={() => onDone(false)} disabled={busy}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" disabled={busy}>
            {busy && <Spinner size={14} />}
            {busy ? 'Unlocking…' : passwordMode ? 'Unlock' : 'Try again'}
          </Button>
        </div>
      </form>
    </Modal>
  )
}

/**
 * Unlocks the vault when needed. Keyring-protected vaults open without asking; a vault password
 * is asked for in a dialog. Resolves whether the keys are unlocked afterwards.
 */
export function useUnlock() {
  const [request, setRequest] = useState<{
    id: number
    error?: string
    resolve: (unlocked: boolean) => void
  }>()
  const unlock = async (): Promise<boolean> => {
    const status = await queryClient.fetchQuery<EncryptionStatus>({
      queryKey: ['encryption'],
      queryFn: () => api.encryptionStatus(),
      staleTime: 0,
    })
    if (status.vault !== 'locked') return status.vault === 'unlocked'
    let error: string | undefined
    if (status.protection !== 'password') {
      try {
        queryClient.setQueryData(['encryption'], await api.unlockEncryption())
        return true
      } catch (e) {
        error = friendlyError(e)
      }
    }
    return new Promise((resolve) => setRequest({ id: Date.now(), error, resolve }))
  }
  const dialog = (
    <UnlockDialog
      key={request?.id ?? 'closed'}
      open={!!request}
      initialError={request?.error}
      onDone={(unlocked) => {
        request?.resolve(unlocked)
        setRequest(undefined)
      }}
    />
  )
  return [unlock, dialog] as const
}

/** Refreshes everything that shows which keys are trusted. */
export function keysChanged(status?: EncryptionStatus) {
  if (status) queryClient.setQueryData(['encryption'], status)
  void queryClient.invalidateQueries({ queryKey: ['encryption'] })
  void queryClient.invalidateQueries({ queryKey: ['contact-keys'] })
  void queryClient.invalidateQueries({ queryKey: ['recipient-encryption'] })
  // Open messages show whether their signature could be checked.
  void queryClient.invalidateQueries({ queryKey: ['thread'] })
}

/**
 * The keys known for one contact: which one inlark uses, where each came from, and whether it
 * was verified. A changed or conflicting key is explained before anything else, and a key that
 * couldn't be found can be added by hand.
 */
export function ContactKeyDialog({ email, onClose }: { email?: string; onClose: () => void }) {
  const keys = useQuery({
    queryKey: ['contact-keys', email],
    queryFn: () => api.discoverEncryptionKeys(email!),
    enabled: !!email,
    retry: false,
  })
  const status = useEncryption()
  const [busy, setBusy] = useState<string>()
  const [error, setError] = useState('')
  const [adding, setAdding] = useState(false)
  useEffect(() => {
    setAdding(false)
    setError('')
  }, [email])
  const refresh = async () => {
    setBusy('refresh')
    setError('')
    try {
      queryClient.setQueryData(
        ['contact-keys', email],
        await api.discoverEncryptionKeys(email!, true),
      )
      void queryClient.invalidateQueries({ queryKey: ['recipient-encryption'] })
    } catch (e) {
      setError(friendlyError(e))
    } finally {
      setBusy(undefined)
    }
  }
  const changed = (status: EncryptionStatus) => {
    // The new state is known already, even if looking up more keys fails.
    queryClient.setQueryData(
      ['contact-keys', email],
      status.keys.filter((k) => k.email === email!.toLowerCase()),
    )
    keysChanged(status)
    setAdding(false)
  }
  const change = async (fingerprint: string, task: () => Promise<EncryptionStatus>) => {
    setBusy(fingerprint)
    setError('')
    try {
      changed(await task())
    } catch (e) {
      setError(friendlyError(e))
    } finally {
      setBusy(undefined)
    }
  }
  const accept = (fingerprint: string, confirmed: boolean) =>
    change(fingerprint, () => api.acceptEncryptionKey(email!, fingerprint, confirmed))
  const list = keys.data || []
  const current = list.find((k) => k.accepted && !k.retired)
  const active = list.filter((k) => !k.retired)
  const previous = list.filter((k) => k.retired)
  const newKey = !!current && active.some((k) => k !== current && k.usable)
  const conflict = !current && active.filter((k) => k.usable).length > 1
  // The key for one of your own addresses comes with its private key instead.
  const own = !!status.data?.identities.some((i) => i.email === email?.toLowerCase())
  const empty = !keys.isPending && !list.length
  const showAdd = !own && !!email && (adding || empty)
  const card = (key: EncryptionKeySummary, old = false) => {
    const inUse = key === current
    const choosable = !old && key.usable && (!inUse || !key.confirmed)
    // Keys inlark found itself would only come back.
    const removable = key.sources.every((source) => source === 'manual')
    return (
      <div
        key={key.fingerprint}
        className={cn(
          'key-card rounded-lg border border-solid p-3.5 [&+.key-card]:mt-2.5',
          inUse && !newKey ? 'border-primary-solid/45' : 'border-border-strong',
          old && 'opacity-70',
        )}
      >
        <div className="key-card-heading flex items-center gap-2 flex-wrap mb-1">
          <strong className="text-[12px] font-medium text-strong">
            {old
              ? 'Previous key'
              : inUse
                ? 'Key in use'
                : newKey
                  ? 'New key'
                  : 'Key ' + shortFingerprint(key.fingerprint).slice(-9)}
          </strong>
          {!old &&
            (key.confirmed ? (
              <KeyBadge tone="good" icon={BadgeCheck}>
                Verified
              </KeyBadge>
            ) : (
              <KeyBadge>Not verified</KeyBadge>
            ))}
          {key.problem && (
            <KeyBadge tone="danger">{keyProblems[key.problem] || 'Can’t be used'}</KeyBadge>
          )}
        </div>
        <p className="mt-0 mb-2.5 text-[11px] text-muted">
          {removable ? 'Added by you' : 'From ' + keySources(key)}
        </p>
        <FingerprintBlock value={key.fingerprint} />
        {(removable || choosable) && (
          <div className="key-card-actions flex gap-2 mt-3">
            {choosable && !inUse && (
              <Button
                size="small"
                variant={conflict || newKey ? 'default' : 'primary'}
                disabled={!!busy}
                onClick={() => void accept(key.fingerprint, key.confirmed)}
              >
                {busy === key.fingerprint && <Spinner size={12} />}
                {newKey ? 'Use the new key' : 'Use this key'}
              </Button>
            )}
            {choosable && !key.confirmed && (
              <Button
                size="small"
                variant={inUse ? 'primary' : 'default'}
                disabled={!!busy}
                onClick={() => void accept(key.fingerprint, true)}
              >
                <BadgeCheck size={13} />
                {inUse ? 'Mark as verified' : 'Use and mark verified'}
              </Button>
            )}
            {removable && (
              <Button
                size="small"
                variant="ghost"
                className={cn(choosable ? 'ml-auto' : '-ml-2')}
                disabled={!!busy}
                onClick={() =>
                  void change(key.fingerprint, () =>
                    api.removeEncryptionKey(email!, key.fingerprint),
                  )
                }
              >
                Remove
              </Button>
            )}
          </div>
        )}
      </div>
    )
  }
  // Some domains refuse the lookup outright, so this is no reason for alarm.
  const lookupFailed = keys.isError && (
    <Callout icon={AlertCircle} title="Couldn’t look up keys" className="mb-3">
      {friendlyError(keys.error)}
    </Callout>
  )
  const footer = (
    <div className={modalActions}>
      <div className="modal-action-start flex gap-1">
        <Button variant="ghost" disabled={!!busy || keys.isPending} onClick={() => void refresh()}>
          {busy === 'refresh' ? <Spinner size={14} /> : <RefreshCw size={14} />}
          Check again
        </Button>
        {!showAdd && !own && !keys.isPending && (
          <Button variant="ghost" disabled={!!busy} onClick={() => setAdding(true)}>
            <Plus size={14} />
            Add a key…
          </Button>
        )}
      </div>
      <Button onClick={onClose} disabled={!!busy}>
        Done
      </Button>
    </div>
  )
  return (
    <Modal
      open={!!email}
      onOpenChange={(open) => {
        if (!open && !busy) onClose()
      }}
      title={'Keys for ' + (email || 'this contact')}
      description={
        showAdd && current
          ? 'The key you add replaces the one in use.'
          : showAdd
            ? (keys.isError
                ? ''
                : 'No key was found with their mail provider or in mail they sent you. ') +
              'Add their public key to encrypt mail to them.'
            : !keys.isPending && !current
              ? 'Choose the key inlark should use to encrypt mail to them.'
              : 'inlark encrypts mail to ' + (email || 'them') + ' with the key in use.'
      }
      className="w-[min(520px,_calc(100vw_-_40px))]"
    >
      {keys.isPending && (
        <div className="flex items-center gap-2 py-6 justify-center text-muted text-[12px]">
          <Spinner size={14} /> Looking for keys…
        </div>
      )}
      {!showAdd && lookupFailed}
      {showAdd ? (
        <>
          <AddContactKey
            key={email}
            email={email}
            current={current}
            onBack={empty ? undefined : () => setAdding(false)}
            intro={lookupFailed}
            onAdded={changed}
            footer={
              <>
                {error && <FormError>{error}</FormError>}
                {footer}
              </>
            }
          />
        </>
      ) : (
        <>
          {newKey && (
            <Callout
              tone="warning"
              icon={AlertCircle}
              title="This contact’s key changed"
              className="mb-4"
            >
              <p>
                This is normal after someone sets up a new device or app, but it can also mean
                someone is pretending to be them. Check the new fingerprint with {email} before
                using it.
              </p>
            </Callout>
          )}
          {conflict && (
            <Callout
              tone="warning"
              icon={AlertCircle}
              title="Choose the right key"
              className="mb-4"
            >
              <p>Several keys were found for {email}. Ask them which fingerprint is theirs.</p>
            </Callout>
          )}
          {current && card(current)}
          {active.filter((k) => k !== current).map((k) => card(k))}
          {previous.length > 0 && (
            <div className="previous-keys mt-4">{previous.map((k) => card(k, true))}</div>
          )}
          {list.some((k) => !k.confirmed && !k.retired) && (
            <p className="mt-4 mb-0 text-[11px] leading-[1.6] text-muted">
              To verify a key, compare its fingerprint with {email} in person or on a call. If every
              group matches, only they can read what you encrypt to it.
            </p>
          )}
          {error && <FormError>{error}</FormError>}
          {footer}
        </>
      )}
    </Modal>
  )
}
