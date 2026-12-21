import { describe, expect, it, vi } from 'vitest'
import type { Draft, Message } from '@inlark/core'
import {
  deletable,
  draftForEditor,
  draftAtOffset,
  type DraftItem,
} from '../apps/desktop/src/renderer/src/DraftList'
import { selectConversation } from '../apps/desktop/src/renderer/src/selection'

const local = (id: string, patch: Partial<Draft> = {}): DraftItem => ({
  key: 'local:' + id,
  kind: 'local',
  draft: { id, accountId: 'home', status: 'local', ...patch } as Draft,
})
const server: DraftItem = {
  kind: 'server',
  key: 'server:home:1',
  message: { accountId: 'home', id: '1' } as Message,
}
const lockedServer: DraftItem = {
  kind: 'server',
  key: 'server:home:2',
  message: {
    accountId: 'home',
    id: '2',
    security: { encrypted: true, state: 'locked' },
  } as Message,
}
const locked = local('1', { encryption: 'encrypt', locked: true, text: '' })
const saved = { id: '1', accountId: 'home', encryption: 'encrypt', text: 'My draft' } as Draft

describe('keyboard actions in Drafts', () => {
  it('steps and opens in display order including drafts only on this device', () => {
    const items = [server, local('1'), local('2')]
    expect(draftAtOffset(items, '', 1)).toBe(server)
    expect(draftAtOffset(items, server.key, 1)).toBe(items[1])
    expect(draftAtOffset(items, items[1].key, 0)).toBe(items[1])
    expect(draftAtOffset(items, items[2].key, 1)).toBe(items[2])
    expect(draftAtOffset(items, items[2].key, -1)).toBe(items[1])
    expect(draftAtOffset([], '', 0)).toBeUndefined()
  })

  it('keeps sending, unconfirmed and locked drafts out of selections and range deletes', () => {
    const items = [
      server,
      local('sending', { status: 'sending' }),
      locked,
      lockedServer,
      local('uncertain', { status: 'uncertain' }),
      local('2'),
    ]
    const keys = items.filter(deletable).map((item) => item.key)
    expect(keys).toEqual([server.key, 'local:2'])
    expect(selectConversation(keys, new Set(), locked.key)).toEqual(new Set())
    expect(selectConversation(keys, new Set(), 'local:2', server.key)).toEqual(new Set(keys))
  })
})

describe('opening a protected draft', () => {
  it('unlocks and loads the original content before editing a local stub', async () => {
    const api = { drafts: vi.fn(async () => [saved]), resumeDraft: vi.fn() }
    const unlock = vi.fn(async () => true)
    expect(await draftForEditor(locked, api, unlock)).toBe(saved)
    expect(unlock).toHaveBeenCalledOnce()
    expect(api.resumeDraft).not.toHaveBeenCalled()
  })

  it('also recognizes a protected local copy returned when resuming a server draft', async () => {
    const api = {
      drafts: vi.fn(async () => [saved]),
      resumeDraft: vi.fn(async () => ({ ...saved, text: '', locked: true })),
    }
    expect(await draftForEditor(server, api, async () => true)).toBe(saved)
    expect(api.resumeDraft).toHaveBeenCalledWith('home', '1')
  })

  it('does not request the body of a locked server draft when unlocking is cancelled', async () => {
    const api = { drafts: vi.fn(), resumeDraft: vi.fn() }
    expect(await draftForEditor(lockedServer, api, async () => false)).toBeUndefined()
    expect(api.resumeDraft).not.toHaveBeenCalled()
  })

  it('does not reopen sent drafts from an outdated server listing', async () => {
    const api = {
      drafts: vi.fn(),
      resumeDraft: vi.fn(async () => ({ ...saved, status: 'sent' as const })),
    }
    await expect(draftForEditor(server, api, async () => true)).rejects.toThrow()
  })

  it('never hands a blank stub to the editor on cancellation or a failed reload', async () => {
    const api = {
      drafts: vi.fn(async () => [{ ...saved, text: '', locked: true }]),
      resumeDraft: vi.fn(),
    }
    expect(await draftForEditor(locked, api, async () => false)).toBeUndefined()
    expect(api.drafts).not.toHaveBeenCalled()
    await expect(draftForEditor(locked, api, async () => true)).rejects.toThrow()
  })
})
