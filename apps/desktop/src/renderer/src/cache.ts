import { openDB } from 'idb'
import { QueryClient, dehydrate, hydrate } from '@tanstack/react-query'
import type { Draft } from '@inlark/core'
import { isDemo, api } from './api'

const database = openDB(
  'inlark-' +
    (isDemo
      ? new URLSearchParams(location.search).has('stress')
        ? 'demo-stress'
        : 'demo'
      : 'mail'),
  1,
  {
    upgrade(db) {
      db.createObjectStore('cache')
      db.createObjectStore('drafts', { keyPath: 'id' })
    },
  },
)
export const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 30_000,
      gcTime: 30 * 60_000,
      retry: 1,
      networkMode: 'always',
      refetchOnWindowFocus: false,
    },
    mutations: { networkMode: 'always', retry: false },
  },
})
let timer: ReturnType<typeof setTimeout> | undefined
export async function restoreCache() {
  try {
    const value = await (await database).get('cache', 'queries-v1')
    if (value && Date.now() - value.at < 7 * 86400_000) {
      for (const query of value.state.queries || [])
        query.state.data = redactEncrypted(query.state.data)
      hydrate(queryClient, value.state)
      // Protected bodies were redacted and local attachment handles belong to the old process.
      // Refresh only those threads when next opened, even after a very quick restart.
      await queryClient.invalidateQueries({
        queryKey: ['thread'],
        predicate: ({ state }) =>
          Array.isArray(state.data) &&
          state.data.some(
            (message) =>
              message.security?.encrypted ||
              message.attachments?.some((a: { blobId: string }) =>
                a.blobId.startsWith('decrypted:'),
              ),
          ),
      })
    }
  } catch {
    /* A cache failure must not prevent the mail client starting. */
  }
  queryClient.getQueryCache().subscribe((event) => {
    if (event.type !== 'updated' || event.action.type !== 'success' || event.action.manual) return
    if (timer) clearTimeout(timer)
    timer = setTimeout(() => {
      const state = cacheSnapshot(queryClient)
      void database
        .then((db) => db.put('cache', { at: Date.now(), state }, 'queries-v1'))
        .catch(() => {})
    }, 500)
  })
}
export function cacheSnapshot(client: QueryClient) {
  const state = dehydrate(client, {
    shouldDehydrateMutation: () => false,
    shouldDehydrateQuery: (q) =>
      ['mail', 'thread', 'mailboxes', 'identities'].includes(String(q.queryKey[0])) &&
      q.state.status === 'success',
  })
  // Dehydrated data still points into the live cache. Trim the window before copying it.
  const recent = state.queries
    .sort((a, b) => b.state.dataUpdatedAt - a.state.dataUpdatedAt)
    .slice(0, 80)
  const snapshot: typeof state = { ...state, queries: [] }
  let length = JSON.stringify(snapshot).length
  for (const query of recent) {
    const data = query.state.data as { pages?: unknown[]; pageParams?: unknown[] } | undefined
    const trimmed =
      data?.pages && data.pageParams
        ? { ...data, pages: data.pages.slice(0, 3), pageParams: data.pageParams.slice(0, 3) }
        : data
    const entry = { ...query, state: { ...query.state, data: redactEncrypted(trimmed) } }
    // The empty snapshot already includes the brackets. Each later entry adds one comma.
    length += JSON.stringify(entry).length + (snapshot.queries.length ? 1 : 0)
    if (length > 25_000_000) break
    snapshot.queries.push(entry)
  }
  return snapshot
}
export function redactEncrypted(value: unknown): any {
  if (Array.isArray(value)) return value.map(redactEncrypted)
  if (!value || typeof value !== 'object') return value
  const record = value as Record<string, any>
  const { authCandidate: _, ...persistable } = record
  if (record.security?.encrypted)
    return {
      ...persistable,
      html: undefined,
      text: undefined,
      preview: '',
      attachments: [],
      security: { ...record.security, state: 'locked' },
    }
  // The rest object is already a private copy. Reuse it as we redact nested values.
  for (const key of Object.keys(persistable)) persistable[key] = redactEncrypted(persistable[key])
  return persistable
}
export async function localSaveDraft(draft: Draft) {
  const db = await database
  if (draft.encryption === 'encrypt') {
    // Main-process durable protection must succeed before removing an earlier plaintext save.
    await api.saveDraft(draft)
    await db.delete('drafts', draft.id)
    return
  }
  await db.put('drafts', draft)
}
export async function localDrafts(): Promise<Draft[]> {
  return (await database).getAll('drafts')
}
export async function localDeleteDraft(id: string) {
  await (await database).delete('drafts', id)
}
export async function purgeAccountCache(ids: string[]) {
  queryClient.removeQueries({ predicate: (q) => q.queryKey[0] !== 'bootstrap' })
  const db = await database
  await db.clear('cache')
  for (const draft of await db.getAll('drafts'))
    if (ids.includes(draft.accountId)) await db.delete('drafts', draft.id)
}

export async function clearDecryptedCache() {
  if (timer) clearTimeout(timer)
  await queryClient.cancelQueries({
    predicate: (q) =>
      ['thread', 'mail', 'drafts', 'recipient-encryption'].includes(String(q.queryKey[0])),
  })
  queryClient.removeQueries({
    predicate: (q) =>
      ['thread', 'mail', 'drafts', 'recipient-encryption'].includes(String(q.queryKey[0])),
  })
  await (await database).clear('cache')
}
