import { cn } from '@inlark/ui'
import { useState } from 'react'
import { AlertCircle, Check, RefreshCw, Send } from '@inlark/ui/icons'
import { Button, Modal, Spinner } from '@inlark/ui'
import {
  friendlyError,
  type Account,
  type Address,
  type Draft,
  type SubmissionSummary,
} from '@inlark/core'
import { api } from './api'
import { queryClient, localSaveDraft } from './cache'
import { AccountMark } from './AccountMark'
import { shortDate } from './mail-date'

const who = (list: Address[]) =>
  list.map((a) => (a.name ? a.name + ' <' + a.email + '>' : a.email)).join(', ')

const copyState = {
  pending: 'Copy in Sent pending',
  uncertain: 'Copy in Sent not confirmed',
  failed: 'Copy in Sent failed',
} as const

/** What happened to a send, in words, and how much it needs the user. */
function describe(s: SubmissionSummary): {
  state: string
  detail: string
  tone: 'attention' | 'quiet'
} {
  if (s.state === 'unsent')
    return {
      state: 'Not sent',
      detail:
        'inlark closed while this message was waiting to be sent, so it never left. It’s back in your drafts.',
      tone: 'attention',
    }
  if (s.state === 'uncertain')
    return {
      state: 'Delivery unconfirmed',
      detail:
        'The server may have accepted this message. Check again before sending a replacement, or recipients may get it twice.',
      tone: 'attention',
    }
  if (s.state === 'partial')
    return {
      state: 'Partially sent' + (s.sentCopy ? ' · ' + copyState[s.sentCopy] : ''),
      detail: s.rejected?.length
        ? 'Not delivered to ' + who(s.rejected) + '. Everyone else received it.'
        : 'Some recipients refused the message. Everyone else received it.',
      tone: 'attention',
    }
  return {
    state: 'Sent · ' + copyState[s.sentCopy || 'pending'],
    detail:
      s.sentCopy === 'failed'
        ? 'Delivered, but its copy couldn’t be saved in Sent' + (s.error ? ': ' + s.error : '.')
        : s.sentCopy === 'uncertain'
          ? 'Delivered. Saving its copy in Sent may not have finished; retrying checks for it first.'
          : 'Delivered. Its copy in Sent hasn’t been saved yet.',
    tone: 'quiet',
  }
}

/** Sends that still need a decision: filing retries, refused recipients, unconfirmed delivery. */
export function SubmissionList({
  submissions,
  accounts,
  onOpenDraft,
  notify,
}: {
  submissions: SubmissionSummary[]
  accounts: Account[]
  onOpenDraft: (draft: Draft) => void
  notify: (message: string, tone?: 'error') => void
}) {
  const [working, setWorking] = useState<Record<string, string>>({})
  const [replace, setReplace] = useState<SubmissionSummary>()
  const [dismiss, setDismiss] = useState<SubmissionSummary>()
  if (!submissions.length) return null
  const run = async (s: SubmissionSummary, action: string, task: () => Promise<void>) => {
    setWorking((current) => ({ ...current, [s.draftId]: action }))
    try {
      await task()
    } catch (e) {
      notify(friendlyError(e), 'error')
    } finally {
      setWorking(({ [s.draftId]: _done, ...rest }) => rest)
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ['submissions'] }),
        queryClient.invalidateQueries({ queryKey: ['drafts'] }),
      ])
    }
  }
  const openDraft = async (draft: Draft) => {
    // The shared editor flow unlocks and reloads protected placeholders before using them.
    if (!draft.locked) await localSaveDraft(draft)
    onOpenDraft(draft)
  }
  const actions = (s: SubmissionSummary) => {
    const busy = working[s.draftId]
    const label = (action: string, text: string) =>
      busy === action ? (
        <>
          <Spinner size={12} />
          {text}
        </>
      ) : (
        text
      )
    const retryFiling = s.sentCopy && (
      <Button
        size="small"
        disabled={!!busy}
        title="Saves the copy in Sent again. The message is not sent again."
        onClick={() =>
          void run(s, 'filing', async () => {
            const result = await api.retrySentCopy(s.draftId)
            notify(
              result.sentCopy === 'pending'
                ? 'The copy still couldn’t be saved in Sent. The message itself was delivered.'
                : 'Copy saved in Sent.',
              result.sentCopy === 'pending' ? 'error' : undefined,
            )
          })
        }
      >
        {label('filing', 'Retry filing')}
      </Button>
    )
    const dismissButton = (
      <Button
        size="small"
        variant="ghost"
        disabled={!!busy}
        onClick={() =>
          s.state === 'uncertain'
            ? setDismiss(s)
            : void run(s, 'dismiss', () => api.dismissSubmission(s.draftId))
        }
      >
        Dismiss
      </Button>
    )
    if (s.state === 'uncertain')
      return (
        <>
          <Button
            size="small"
            disabled={!!busy}
            onClick={() =>
              void run(s, 'check', async () => {
                const result = await api.reconcile(s.draftId)
                notify(
                  result.status === 'sent' ? 'Delivery confirmed.' : result.message,
                  result.status === 'uncertain' ? 'error' : undefined,
                )
              })
            }
          >
            {label('check', 'Check again')}
          </Button>
          <Button size="small" variant="ghost" disabled={!!busy} onClick={() => setReplace(s)}>
            Send a replacement…
          </Button>
          {dismissButton}
        </>
      )
    if (s.state === 'unsent')
      return (
        <>
          <Button
            size="small"
            disabled={!!busy}
            onClick={() =>
              void run(s, 'open', async () => {
                const draft = (await api.drafts()).find((d) => d.id === s.draftId)
                if (!draft) throw new Error('This draft is no longer available.')
                await openDraft(draft)
              })
            }
          >
            {label('open', 'Open draft')}
          </Button>
          {dismissButton}
        </>
      )
    if (s.state === 'partial')
      return (
        <>
          {!!s.rejected?.length && (
            <Button
              size="small"
              disabled={!!busy}
              onClick={() =>
                void run(s, 'recover', async () => {
                  await openDraft(await api.recoverRejected(s.draftId))
                })
              }
            >
              {label('recover', 'Create draft to refused recipients')}
            </Button>
          )}
          {retryFiling}
          {dismissButton}
        </>
      )
    return (
      <>
        {retryFiling}
        {dismissButton}
      </>
    )
  }
  return (
    <section className="submissions" aria-labelledby="submissions-title">
      <h2
        className="draft-section-label flex h-9 items-center border-y border-border bg-field px-(--mail-gutter) text-[12px] font-medium text-secondary"
        id="submissions-title"
      >
        Needs attention
      </h2>
      {submissions.map((s) => {
        const account = accounts.find((a) => a.id === s.accountId)
        const text = describe(s)
        const attention = text.tone === 'attention'
        return (
          <div
            className="submission flex items-start gap-4 border-border px-(--mail-gutter) py-3.5 [&+.submission]:border-t @max-[900px]/mail:gap-3"
            key={s.draftId}
          >
            <span
              className={cn(
                'submission-icon mt-0.5 grid w-4 shrink-0 place-items-center',
                attention ? 'text-draft' : 'text-muted',
              )}
              aria-hidden="true"
            >
              {s.state === 'uncertain' || s.state === 'unsent' ? (
                <AlertCircle size={16} />
              ) : s.state === 'partial' ? (
                <Send size={16} />
              ) : s.sentCopy === 'failed' ? (
                <RefreshCw size={15} />
              ) : (
                <Check size={16} />
              )}
            </span>
            <div className="submission-text min-w-0 flex-1">
              <div className="flex items-start gap-4 @max-[680px]/mail:gap-2">
                <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2.5 gap-y-1">
                  <strong className="text-[13px] font-[550] leading-5 text-strong [overflow-wrap:anywhere]">
                    {s.subject || '(No subject)'}
                  </strong>
                  <span
                    className={cn(
                      'submission-state rounded-xs px-1.5 text-[11px] font-medium leading-5',
                      attention ? 'bg-draft/10 text-draft' : 'bg-strong/5 text-secondary',
                    )}
                  >
                    {text.state}
                  </span>
                </div>
                {account && (
                  <span
                    className="submission-account inline-flex max-w-[25%] items-center gap-1.5 text-[12px] leading-5 text-muted"
                    title={account.name + ' · ' + account.email}
                  >
                    <AccountMark account={account} size={16} />
                    <span className="truncate">{account.name}</span>
                  </span>
                )}
                <time
                  className="shrink-0 text-[12px] leading-5 text-muted tabular-nums"
                  dateTime={s.at}
                  title={new Date(s.at).toLocaleString()}
                >
                  {shortDate(s.at)}
                </time>
              </div>
              <p className="submission-detail mt-1 max-w-[90ch] text-[12px] leading-[1.6] text-secondary [overflow-wrap:anywhere]">
                {text.detail}
              </p>
              <div className="submission-actions mt-2.5 flex flex-wrap gap-1.5 [&>.button]:min-h-7 [&>.button]:text-[12px]">
                {actions(s)}
              </div>
            </div>
          </div>
        )
      })}
      <Modal
        open={!!replace}
        className="[overflow-wrap:anywhere]"
        onOpenChange={(open) => {
          if (!open) setReplace(undefined)
        }}
        title="Send a replacement?"
        description={
          'inlark couldn’t confirm whether “' +
          (replace?.subject || '(No subject)') +
          '” was delivered. If it was, recipients will receive it twice.'
        }
      >
        <p className="modal-body-text m-0 text-[12px] leading-[1.6] text-secondary">
          The replacement opens as a new draft for you to review. Nothing is sent until you choose
          Send. The unconfirmed message stays listed here, so you can still check it.
        </p>
        <div
          className={cn(
            'modal-actions flex justify-end gap-2 mt-6 [&>.modal-action-start]:mr-auto [&>.modal-action-start]:-ml-2.5',
            '[&>.modal-action-start]:text-muted [&>.modal-action-start:hover:not(:disabled)]:text-danger',
          )}
        >
          <Button onClick={() => setReplace(undefined)}>Cancel</Button>
          <Button
            variant="primary"
            onClick={() => {
              const s = replace
              setReplace(undefined)
              if (s)
                void run(s, 'replace', async () => {
                  await openDraft(await api.replaceUncertain(s.draftId))
                })
            }}
          >
            Create replacement draft
          </Button>
        </div>
      </Modal>
      <Modal
        open={!!dismiss}
        className="[overflow-wrap:anywhere]"
        onOpenChange={(open) => {
          if (!open) setDismiss(undefined)
        }}
        title="Stop tracking this message?"
        description={
          'inlark will stop checking whether “' +
          (dismiss?.subject || '(No subject)') +
          '” was delivered and remove its unconfirmed draft from this device. Look in Sent first if you’re unsure.'
        }
      >
        <div
          className={cn(
            'modal-actions flex justify-end gap-2 mt-6 [&>.modal-action-start]:mr-auto [&>.modal-action-start]:-ml-2.5',
            '[&>.modal-action-start]:text-muted [&>.modal-action-start:hover:not(:disabled)]:text-danger',
          )}
        >
          <Button onClick={() => setDismiss(undefined)}>Keep tracking</Button>
          <Button
            variant="danger"
            onClick={() => {
              const s = dismiss
              setDismiss(undefined)
              if (s) void run(s, 'dismiss', () => api.dismissSubmission(s.draftId))
            }}
          >
            Dismiss
          </Button>
        </div>
      </Modal>
    </section>
  )
}
