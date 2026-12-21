import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createElement } from '../apps/desktop/node_modules/react'
import { renderToStaticMarkup } from '../apps/desktop/node_modules/react-dom/server'
import type { Draft } from '../packages/core/src'
import { api } from '../apps/desktop/src/renderer/src/api'
import { localSaveDraft, queryClient } from '../apps/desktop/src/renderer/src/cache'
import { useHeldSends } from '../apps/desktop/src/renderer/src/held-sends'
import { toasts } from '../apps/desktop/src/renderer/src/Toasts'

vi.mock('../apps/desktop/src/renderer/src/api', () => ({ api: { cancelSend: vi.fn() } }))
vi.mock('../apps/desktop/src/renderer/src/cache', () => ({
  localSaveDraft: vi.fn(),
  queryClient: { invalidateQueries: vi.fn() },
}))
vi.mock('../apps/desktop/src/renderer/src/Toasts', () => ({ toasts: { show: vi.fn() } }))

const draft: Draft = {
  id: 'held',
  accountId: 'account',
  identityId: 'identity',
  to: [{ name: 'Friend', email: 'friend@example.com' }],
  cc: [],
  bcc: [],
  subject: 'Trip plans',
  html: '<p>Hello</p>',
  text: 'Hello',
  attachments: [],
  updatedAt: '2026-09-23T10:00:00Z',
  status: 'local',
}
const send = {
  draftId: draft.id,
  accountId: draft.accountId,
  subject: draft.subject,
  sendAt: '2026-09-23T10:00:05Z',
}
const other = { ...draft, id: 'new', subject: 'Just typed', text: 'Not yet saved' }

function setup(initial?: Draft) {
  let composer = initial
  let undo!: ReturnType<typeof useHeldSends>['undo']
  function Probe() {
    undo = useHeldSends((update) => {
      composer = typeof update === 'function' ? update(composer) : update
    }).undo
    return null
  }
  renderToStaticMarkup(createElement(Probe))
  return {
    undo: () => undo(send),
    open: (draft: Draft) => (composer = draft),
    current: () => composer,
  }
}

describe('Undo Send in the composer', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(api.cancelSend).mockResolvedValue(draft)
    vi.mocked(localSaveDraft).mockResolvedValue(undefined)
  })

  it('reopens the canceled message when the composer is free', async () => {
    const app = setup()
    await app.undo()
    expect(api.cancelSend).toHaveBeenCalledWith(draft.id)
    expect(app.current()).toBe(draft)
  })

  it('keeps unsaved work open and tells the user where to find the canceled message', async () => {
    const app = setup(other)
    await app.undo()
    expect(app.current()).toBe(other)
    expect(localSaveDraft).toHaveBeenCalledWith(draft)
    expect(queryClient.invalidateQueries).toHaveBeenCalledWith({ queryKey: ['drafts'] })
    expect(toasts.show).toHaveBeenLastCalledWith(
      { text: 'Sending undone. “Trip plans” is in Drafts.' },
      undefined,
    )
  })

  it('preserves a composer opened while cancellation is pending', async () => {
    const cancel = Promise.withResolvers<Draft>()
    vi.mocked(api.cancelSend).mockReturnValueOnce(cancel.promise)
    const app = setup()
    const pending = app.undo()
    app.open(other)
    cancel.resolve(draft)
    await pending
    expect(app.current()).toBe(other)
  })

  it('preserves a composer opened while the local copy is being saved', async () => {
    const app = setup()
    vi.mocked(localSaveDraft).mockImplementationOnce(async () => {
      app.open(other)
    })
    await app.undo()
    expect(app.current()).toBe(other)
  })
})
