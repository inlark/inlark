import { useEffect, useRef, useState, type ReactNode } from 'react'
import { Button, Spinner, cn } from '@inlark/ui'
import { BadgeCheck, FileImport } from '@inlark/ui/icons'
import {
  friendlyError,
  type EncryptionKeyPreview,
  type EncryptionKeySummary,
  type EncryptionStatus,
} from '@inlark/core'
import { api } from './api'
import {
  FingerprintBlock,
  FormError,
  KeyBadge,
  StateIcon,
  keyProblems,
  modalActions,
} from './encryption-ui'

const maxKeySize = 1024 * 1024
const keyDate = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' })
const armored = /-----BEGIN PGP [\s\S]*-----END PGP /

/**
 * Adds a contact's public key from a file or copied text. The key is shown for comparison
 * before it is saved, because nothing else vouches for where it came from.
 */
export function AddContactKey({
  email,
  current,
  intro,
  onAdded,
  onBack,
  footer,
}: {
  email: string
  /** The key in use, which adding another one replaces. */
  current?: EncryptionKeySummary
  /** Shown until a key was read. */
  intro?: ReactNode
  onAdded: (status: EncryptionStatus) => void
  /** Leaves without adding a key, when there is something to go back to. */
  onBack?: () => void
  /** Replaces the way back while there is nothing to go back to. */
  footer?: ReactNode
}) {
  const [pasting, setPasting] = useState(false)
  const [text, setText] = useState('')
  const [found, setFound] = useState<{ data: string | Uint8Array; keys: EncryptionKeyPreview[] }>()
  const [dragging, setDragging] = useState(false)
  const [busy, setBusy] = useState<string>()
  const [error, setError] = useState('')
  const input = useRef<HTMLInputElement>(null)
  const read = async (source: string | File) => {
    if (busy) return
    setBusy('read')
    setError('')
    try {
      if (typeof source !== 'string' && source.size > maxKeySize)
        throw new Error('This file is too large to be a public key.')
      const data = typeof source === 'string' ? source : new Uint8Array(await source.arrayBuffer())
      setFound({ data, keys: await api.readEncryptionKeys(email, data) })
    } catch (e) {
      setFound(undefined)
      setError(friendlyError(e))
    } finally {
      setBusy(undefined)
    }
  }
  const add = async (fingerprint: string, confirmed: boolean) => {
    setBusy(fingerprint)
    setError('')
    try {
      onAdded(await api.addEncryptionKey(email, found!.data, fingerprint, confirmed))
    } catch (e) {
      setError(friendlyError(e))
    } finally {
      setBusy(undefined)
    }
  }
  const latest = useRef(read)
  latest.current = read
  useEffect(() => {
    // Files can be dropped anywhere, so a near miss isn't lost.
    const hasFile = (event: DragEvent) => !!event.dataTransfer?.types.includes('Files')
    const over = (event: DragEvent) => {
      if (!hasFile(event)) return
      event.preventDefault()
      setDragging(true)
    }
    const leave = (event: DragEvent) => {
      if (!event.relatedTarget) setDragging(false)
    }
    const drop = (event: DragEvent) => {
      if (!hasFile(event)) return
      event.preventDefault()
      // The composer behind this dialog must not take the file as well.
      event.stopPropagation()
      setDragging(false)
      const file = event.dataTransfer?.files[0]
      if (file) void latest.current(file)
    }
    const paste = (event: ClipboardEvent) => {
      const file = event.clipboardData?.files[0]
      const copied = event.clipboardData?.getData('text/plain') || ''
      if (!file && !armored.test(copied)) return
      event.preventDefault()
      event.stopPropagation()
      void latest.current(file || copied)
    }
    window.addEventListener('dragover', over, true)
    window.addEventListener('dragleave', leave, true)
    window.addEventListener('drop', drop, true)
    window.addEventListener('paste', paste, true)
    return () => {
      window.removeEventListener('dragover', over, true)
      window.removeEventListener('dragleave', leave, true)
      window.removeEventListener('drop', drop, true)
      window.removeEventListener('paste', paste, true)
    }
  }, [])

  if (found) {
    return (
      <>
        {found.keys.map((key) => {
          const same = key.fingerprint === current?.fingerprint
          return (
            <div
              key={key.fingerprint}
              className={cn(
                'key-card rounded-lg border border-solid p-3.5 [&+.key-card]:mt-2.5',
                key.usable ? 'border-primary-solid/45' : 'border-border-strong',
              )}
            >
              <div className="flex items-center gap-2 flex-wrap mb-1">
                <strong className="text-[13px] font-medium text-strong [overflow-wrap:anywhere]">
                  {key.name || email}
                </strong>
                {same && <KeyBadge>Key in use</KeyBadge>}
                {key.problem && (
                  <KeyBadge tone="danger">{keyProblems[key.problem] || 'Can’t be used'}</KeyBadge>
                )}
              </div>
              <p className="mt-0 mb-2.5 text-[11px] text-muted [overflow-wrap:anywhere]">
                {key.name && email + ' · '}
                {'Created ' + keyDate.format(new Date(key.created))}
                {' · '}
                {!key.expires
                  ? 'Doesn’t expire'
                  : (key.problem === 'expired' ? 'Expired ' : 'Expires ') +
                    keyDate.format(new Date(key.expires))}
              </p>
              <FingerprintBlock value={key.fingerprint} />
              {key.usable ? (
                <div className="flex gap-2 mt-3">
                  <Button
                    size="small"
                    variant="primary"
                    disabled={!!busy}
                    onClick={() => void add(key.fingerprint, false)}
                  >
                    {busy === key.fingerprint && <Spinner size={12} />}
                    {same ? 'Update key' : 'Use this key'}
                  </Button>
                  {!(same && current?.confirmed) && (
                    <Button
                      size="small"
                      disabled={!!busy}
                      onClick={() => void add(key.fingerprint, true)}
                    >
                      <BadgeCheck size={13} />
                      {same ? 'Update and mark verified' : 'Use and mark verified'}
                    </Button>
                  )}
                </div>
              ) : (
                <p className="mt-3 mb-0 text-[12px] leading-[1.6] text-secondary">
                  You can’t encrypt with this key. Ask {email} for their current one.
                </p>
              )}
            </div>
          )
        })}
        {found.keys.some((key) => key.usable) && (
          <p className="mt-4 mb-0 text-[11px] leading-[1.6] text-muted">
            To verify it, compare this fingerprint with the one {email} published or gave you. If
            every group matches, only they can read what you encrypt to it.
          </p>
        )}
        {error && <FormError>{error}</FormError>}
        <div className={modalActions}>
          <Button
            variant="ghost"
            className="modal-action-start"
            disabled={!!busy}
            onClick={() => {
              setFound(undefined)
              setText('')
              setError('')
            }}
          >
            Back
          </Button>
        </div>
      </>
    )
  }
  return (
    <>
      {intro}
      {pasting ? (
        <form
          id="paste-contact-key"
          onSubmit={(e) => {
            e.preventDefault()
            if (text.trim()) void read(text)
          }}
        >
          <label className="block text-[12px]">
            Public key
            <textarea
              autoFocus
              spellCheck={false}
              autoComplete="off"
              className="block mt-1.5 h-38 resize-none font-mono text-[11px] leading-[1.6]"
              placeholder={'-----BEGIN PGP PUBLIC KEY BLOCK-----\n…'}
              value={text}
              aria-invalid={!!error || undefined}
              onChange={(e) => {
                setText(e.target.value)
                setError('')
              }}
            />
          </label>
        </form>
      ) : (
        <div
          className={cn(
            'key-drop flex flex-col items-center text-center py-6 px-5 rounded-xl border border-dashed',
            'transition-[background,border-color] duration-120 ease-[ease]',
            dragging ? 'border-primary-solid bg-primary-tint' : 'border-border-strong',
          )}
        >
          <StateIcon icon={FileImport} tone={dragging ? 'accent' : 'neutral'} size={36} />
          <strong className="mt-3 text-[13px] font-medium text-strong">
            {dragging ? 'Drop to read the key' : 'Drop their public key here'}
          </strong>
          <p className="mt-1 mb-4 max-w-84 text-[12px] leading-[1.6] text-muted text-balance">
            Usually an .asc file. Many companies offer theirs on their security or contact page.
          </p>
          <div className="flex gap-2">
            <Button
              size="small"
              variant="primary"
              disabled={!!busy}
              onClick={() => input.current?.click()}
            >
              {busy && <Spinner size={12} />}
              Choose file…
            </Button>
            <Button
              size="small"
              disabled={!!busy}
              onClick={() => {
                setPasting(true)
                setError('')
              }}
            >
              Paste as text
            </Button>
          </div>
          <input
            ref={input}
            type="file"
            className="hidden"
            aria-label="Public key file"
            // Without a filter, keys saved under any name can be chosen on every platform.
            onChange={(e) => {
              const file = e.target.files?.[0]
              // Choosing the same file again must still count as a change.
              e.target.value = ''
              if (file) void read(file)
            }}
          />
        </div>
      )}
      {error && <FormError>{error}</FormError>}
      {pasting ? (
        <div className={modalActions}>
          <Button
            variant="ghost"
            className="modal-action-start"
            disabled={!!busy}
            onClick={() => {
              setPasting(false)
              setError('')
            }}
          >
            Back
          </Button>
          <Button
            type="submit"
            form="paste-contact-key"
            variant="primary"
            disabled={!!busy || !text.trim()}
          >
            {busy && <Spinner size={14} />}
            Continue
          </Button>
        </div>
      ) : onBack ? (
        <div className={modalActions}>
          <Button variant="ghost" className="modal-action-start" disabled={!!busy} onClick={onBack}>
            Back
          </Button>
        </div>
      ) : (
        footer
      )}
    </>
  )
}
