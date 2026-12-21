import { expect, it, vi } from 'vitest'
import { QueryClient, hydrate } from '../apps/desktop/node_modules/@tanstack/react-query'
import { cacheSnapshot, queryClient, restoreCache } from '../apps/desktop/src/renderer/src/cache'

const get = vi.hoisted(() => vi.fn())
vi.mock('../apps/desktop/node_modules/idb', () => ({ openDB: async () => ({ get }) }))
vi.mock('../apps/desktop/src/renderer/src/api', () => ({ isDemo: false, api: {} }))

const discarded = {
  get text() {
    throw new Error('Traversed data outside the persisted window')
  },
}

it('refreshes session-only attachments and redacted bodies on first open after restart', async () => {
  const saved = new QueryClient()
  saved.setQueryData(['thread', 'plain'], [{ text: 'cached' }])
  saved.setQueryData(['thread', 'signed'], [{ attachments: [{ blobId: 'decrypted:old' }] }])
  saved.setQueryData(['thread', 'encrypted'], [{ text: 'private', security: { encrypted: true } }])
  get.mockResolvedValueOnce({ at: Date.now(), state: cacheSnapshot(saved) })
  await restoreCache()
  const read = (id: string) =>
    queryClient.fetchQuery({
      queryKey: ['thread', id],
      queryFn: async () => [{ text: 'fresh' }],
    })
  expect(await read('plain')).toEqual([{ text: 'cached' }])
  expect(await read('signed')).toEqual([{ text: 'fresh' }])
  expect(await read('encrypted')).toEqual([{ text: 'fresh' }])
})

it('visits only the latest 80 eligible queries and their first three pages', () => {
  const client = new QueryClient()
  client.setQueryData(['thread', 'old'], [discarded], { updatedAt: 1 })
  for (let i = 1; i < 80; i++) client.setQueryData(['mailboxes', i], [], { updatedAt: i + 1 })
  client.setQueryData(['drafts'], [discarded], { updatedAt: 100 })
  const data = {
    pages: ['first', 'second', 'third', discarded],
    pageParams: [null, 50, 100, discarded],
  }
  client.setQueryData(['mail'], data, { updatedAt: 90 })
  const snapshot = cacheSnapshot(client)
  expect(snapshot.queries).toHaveLength(80)
  expect(snapshot.queries[0].state.data).toEqual({
    pages: ['first', 'second', 'third'],
    pageParams: [null, 50, 100],
  })
  expect(snapshot.queries.at(-1)?.queryKey).toEqual(['mailboxes', 1])
  expect(client.getQueryData(['mail'])).toBe(data)
  expect(data.pages).toHaveLength(4)
  expect(data.pageParams).toHaveLength(4)
})

it('redacts the persisted copy without touching the live query or persisting mutations', () => {
  const client = new QueryClient()
  const message = {
    text: 'private',
    authCandidate: { type: 'code', value: '012345' },
    security: { encrypted: true, state: 'decrypted' },
  }
  client.setQueryData(['thread'], [message])
  const mutation = client.getMutationCache().build(client, { mutationKey: ['send'] })
  mutation.state.isPaused = true
  const snapshot = cacheSnapshot(client)
  expect(snapshot.mutations).toEqual([])
  const restored = new QueryClient()
  hydrate(restored, snapshot)
  expect(restored.getQueryData(['thread'])).toEqual([
    { preview: '', attachments: [], security: { encrypted: true, state: 'locked' } },
  ])
  expect(client.getQueryData(['thread'])).toEqual([
    {
      text: 'private',
      authCandidate: { type: 'code', value: '012345' },
      security: { encrypted: true, state: 'decrypted' },
    },
  ])
})

it('keeps the newest prefix whose serialized state fits exactly 25 million characters', () => {
  const client = new QueryClient()
  client.setQueryData(['identities'], ['😀"\n'], { updatedAt: 3 })
  const setBody = (text: string) => client.setQueryData(['thread'], [{ text }], { updatedAt: 2 })
  setBody('')
  const body = 'x'.repeat(25_000_000 - JSON.stringify(cacheSnapshot(client)).length)
  setBody(body)
  expect(JSON.stringify(cacheSnapshot(client)).length).toBe(25_000_000)
  setBody(body + 'x')
  client.setQueryData(['mailboxes'], [discarded], { updatedAt: 1 })
  expect(cacheSnapshot(client).queries.map((q) => q.queryKey)).toEqual([['identities']])
})
