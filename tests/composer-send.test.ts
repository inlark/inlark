import { createElement } from '../apps/desktop/node_modules/react'
import { renderToStaticMarkup } from '../apps/desktop/node_modules/react-dom/server'
import {
  QueryClient,
  QueryClientProvider,
} from '../apps/desktop/node_modules/@tanstack/react-query'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { defaultSettings, type Draft } from '../packages/core/src'
import { api } from '../apps/desktop/src/renderer/src/api'
import { localSaveDraft } from '../apps/desktop/src/renderer/src/cache'
import { Composer } from '../apps/desktop/src/renderer/src/Composer'
import { useShortcutHandlers } from '../apps/desktop/src/renderer/src/shortcuts'

vi.mock('../apps/desktop/src/renderer/src/api', () => ({
  api: {
    reconcile: vi.fn(),
    send: vi.fn(),
    holdSend: vi.fn(),
    drafts: vi.fn(),
    saveDraft: vi.fn(),
  },
  isDemo: false,
}))
vi.mock('../apps/desktop/src/renderer/src/cache', () => ({
  localSaveDraft: vi.fn(async () => {}),
  localDeleteDraft: vi.fn(async () => {}),
}))
vi.mock('../apps/desktop/src/renderer/src/shortcuts', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../apps/desktop/src/renderer/src/shortcuts')>()),
  useShortcutHandlers: vi.fn(),
}))
vi.mock('../apps/desktop/node_modules/@tiptap/react', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../apps/desktop/node_modules/@tiptap/react')>()),
  useEditor: () => null,
}))

const draft: Draft = {
  id: 'draft',
  accountId: 'account',
  identityId: 'sender',
  to: [{ name: 'Friend', email: 'friend@example.org' }],
  cc: [],
  bcc: [],
  subject: 'Hello',
  html: '<p>Hello</p>',
  text: 'Hello',
  attachments: [],
  updatedAt: '2026-10-07T10:00:00Z',
  status: 'local',
  serverId: 'server-copy',
}

function renderComposer(initial: Draft, sender = initial.identityId, undoSendSeconds: 0 | 10 = 0) {
  const client = new QueryClient()
  client.setQueryData(['identities', 'account'], [{ id: sender, email: 'me@example.org' }])
  const onClose = vi.fn()
  renderToStaticMarkup(
    createElement(
      QueryClientProvider,
      { client },
      createElement(Composer, {
        initial,
        container: { current: null },
        mode: 'writing',
        onModeChange: vi.fn(),
        suggestions: [],
        settings: { ...defaultSettings, undoSendSeconds },
        accounts: [
          {
            id: 'account',
            connectionId: 'connection',
            remoteId: 'remote',
            email: 'me@example.org',
            name: 'Personal',
            color: '#aaa',
            status: 'connected',
          },
        ],
        onClose,
        onOpenAccounts: vi.fn(),
        onOpenEncryption: vi.fn(),
        notify: vi.fn(),
        onSaved: vi.fn(),
      }),
    ),
  )
  return { handlers: vi.mocked(useShortcutHandlers).mock.calls[0][1], onClose }
}

describe('composer delivery', () => {
  beforeEach(() => vi.clearAllMocks())

  it('checks the previous attempt without resubmitting or queuing the read-only draft', async () => {
    vi.mocked(api.reconcile).mockResolvedValue({ status: 'sent', message: 'Delivery confirmed.' })
    // The address used for the previous attempt may no longer be a sending identity.
    const { handlers, onClose } = renderComposer({ ...draft, status: 'uncertain' }, 'other', 10)
    expect(handlers.discardDraft?.enabled).toBe(false)
    expect(handlers.send?.enabled).toBe(true)
    handlers.send!.run()
    await vi.waitFor(() => expect(api.reconcile).toHaveBeenCalledExactlyOnceWith('draft'))
    expect(api.send).not.toHaveBeenCalled()
    expect(api.holdSend).not.toHaveBeenCalled()
    expect(localSaveDraft).not.toHaveBeenCalled()
    expect(onClose).toHaveBeenCalledOnce()
  })

  it('keeps unsynced edits if sending fails before the main process saves them', async () => {
    const saved: Draft = {
      ...draft,
      to: [{ name: 'Old', email: 'old@example.org' }],
      text: 'Old body',
      updatedAt: '2026-10-07T09:30:00Z',
    }
    vi.mocked(api.send).mockRejectedValue(new Error('Could not save draft'))
    vi.mocked(api.drafts).mockResolvedValue([saved])
    const { handlers } = renderComposer(draft)
    handlers.send!.run()
    await vi.waitFor(() => expect(api.drafts).toHaveBeenCalledOnce())
    handlers.saveClose!.run()
    await vi.waitFor(() => expect(api.saveDraft).toHaveBeenCalledExactlyOnceWith(draft))
    expect(localSaveDraft).not.toHaveBeenCalledWith(saved)
  })

  it('respects an older unconfirmed send instead of allowing a second attempt', async () => {
    const pending: Draft = { ...draft, status: 'uncertain', updatedAt: '2026-10-07T09:30:00Z' }
    vi.mocked(api.send).mockRejectedValue(new Error('Delivery unconfirmed'))
    vi.mocked(api.drafts).mockResolvedValue([pending])
    const { handlers } = renderComposer(draft)
    handlers.send!.run()
    await vi.waitFor(() => expect(localSaveDraft).toHaveBeenLastCalledWith(pending))
  })
})
