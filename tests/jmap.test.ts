import { describe, it, expect, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import {
  JmapProvider,
  jmapFilter,
  jmapPatch,
  parseUnsubscribe,
  stateChanges,
  type JmapOptions,
} from '../packages/jmap/src'
import { detectAuth } from '../apps/desktop/src/main/auth-detection'
import { ipcSchemas, mergePages } from '../packages/core/src'
const core = 'urn:ietf:params:jmap:core',
  mail = 'urn:ietf:params:jmap:mail',
  submission = 'urn:ietf:params:jmap:submission'
const session = {
  apiUrl: 'https://mail.example/jmap',
  uploadUrl: 'https://mail.example/upload/{accountId}',
  downloadUrl: 'https://mail.example/download/{accountId}/{blobId}/{name}?type={type}',
  username: 'user@example.com',
  accounts: { a: { name: 'Personal', accountCapabilities: { [mail]: {}, [submission]: {} } } },
  capabilities: {
    [core]: { maxObjectsInGet: 100, maxObjectsInSet: 100 },
    [mail]: {},
    [submission]: {},
  },
  primaryAccounts: { [mail]: 'a' },
  state: '1',
}
const raw = (id: string) => ({
  id,
  threadId: 'thread-' + id,
  receivedAt: '2026-09-23T10:00:00Z',
  subject: 'Sample',
  from: [{ email: 'sender@example.com', name: 'Sender' }],
  mailboxIds: { inbox: true },
  keywords: { $seen: true },
})
/** Applies a JSON pointer as RFC 8620 §3.7 does, flattening arrays reached through `*`. */
function pointer(value: any, path: string): any {
  const tokens = path.split('/').slice(1)
  const walk = (current: any, index: number): any => {
    if (index === tokens.length) return current
    if (tokens[index] === '*' && Array.isArray(current))
      return current.flatMap((item) => {
        const found = walk(item, index + 1)
        return Array.isArray(found) ? found : [found]
      })
    return walk(current?.[tokens[index]], index + 1)
  }
  return walk(value, 0)
}
/** Replaces `#name` result references with the values they point to, like a JMAP server. */
function resolveReferences(args: any, responses: any[]): any {
  const resolved: any = {}
  for (const [key, value] of Object.entries<any>(args || {})) {
    if (!key.startsWith('#')) {
      resolved[key] = value
      continue
    }
    const source = responses.find(([name, , tag]) => tag === value.resultOf && name === value.name)
    resolved[key.slice(1)] = source ? pointer(source[1], value.path) : undefined
  }
  return resolved
}
function fixture(
  overrides: Record<string, (args: any) => any> = {},
  downloadBody?: string | Uint8Array,
  options: Partial<JmapOptions> = {},
) {
  const calls: { name: string; args: any }[] = []
  const fetch = vi.fn(async (_url: any, init?: RequestInit) => {
    if (String(_url).includes('/download/') && downloadBody !== undefined)
      return new Response(downloadBody)
    if (!init?.body) return Response.json(session)
    const request = JSON.parse(String(init.body))
    const methodResponses: any[] = []
    for (const [name, rawArgs, tag] of request.methodCalls) {
      const args = resolveReferences(rawArgs, methodResponses)
      methodResponses.push(respond(name, args, tag))
    }
    return Response.json({ methodResponses })
    function respond(name: string, args: any, tag: string) {
      calls.push({ name, args })
      // RFC 8621 §4.1.2.2 forbids Text form for RFC 2369 list headers.
      // Stalwart validates this even when the message has no such header.
      if (name === 'Email/get' && args.properties?.includes('header:List-Unsubscribe:asText'))
        return ['error', { type: 'invalidArguments' }, tag]
      const response =
        overrides[name]?.(args) ??
        (
          {
            'Mailbox/get': {
              list: [
                {
                  id: 'inbox',
                  name: 'Inbox',
                  role: 'inbox',
                  myRights: { mayReadItems: true },
                  totalEmails: 50_000,
                  unreadEmails: 1,
                },
              ],
            },
            'Email/query': {
              ids: Array.from({ length: args.limit || 0 }, (_, i) =>
                String((args.position || 0) + i),
              ),
              total: 50_000,
            },
            'Email/get': { list: (args.ids || []).map(raw) },
            'Thread/get': {
              list: (args.ids || []).map((id: string) => ({
                id,
                emailIds: [id.replace('thread-', '')],
              })),
            },
            'Email/set': { updated: {}, notUpdated: { bad: { type: 'forbidden' } } },
          } as any
        )[name]
      if (response?.methodError) return ['error', { type: response.methodError }, tag]
      return [name, response, tag]
    }
  }) as unknown as typeof globalThis.fetch
  const provider = new JmapProvider({
    serverUrl: 'https://mail.example',
    connectionId: 'test',
    name: 'Test',
    authorization: 'Basic disposable',
    fetch,
    ...options,
  })
  return { provider, fetch, calls }
}
describe('JMAP provider', () => {
  it('loads only one conversation page from a 50k inbox, in one request and without bodies', async () => {
    const { provider, calls, fetch } = fixture()
    const [account] = await provider.connect()
    await provider.mailboxes(account)
    fetch.mockClear()
    const page = await provider.query(account, { view: 'inbox' })
    expect(fetch).toHaveBeenCalledTimes(1)
    expect(page.items).toHaveLength(50)
    expect(page.total).toBe(50_000)
    expect(page.next).toBe(50)
    const emailGets = calls.filter((c) => c.name === 'Email/get')
    // The rows, then every message of their threads.
    expect(emailGets.map((c) => new Set(c.args.ids).size)).toEqual([50, 50])
    expect(emailGets.every((c) => !c.args.fetchAllBodyValues)).toBe(true)
    expect(calls.find((c) => c.name === 'Email/query')?.args.collapseThreads).toBe(true)
  })
  it.each([3, undefined])(
    'continues past a smaller server page limit with total %s',
    async (total) => {
      const ids = ['a', 'b', 'c']
      const { provider } = fixture({
        'Email/query': ({ position }) => ({
          ids: ids.slice(position, position + 2),
          limit: 2,
          total,
        }),
      })
      const [account] = await provider.connect()
      const first = await provider.query(account, { view: 'inbox' })
      expect(first.next).toBe(2)
      const last = await provider.query(account, { view: 'inbox' }, first.next)
      expect(last.items.map((row) => row.id)).toEqual(['thread-c'])
      expect(last.next).toBeUndefined()
    },
  )
  it('continues a partially consumed unified page after IDs missing from Email/get', async () => {
    const ids = ['gone', 'a', 'b', 'c']
    const { provider } = fixture({
      'Email/query': ({ position }) => ({ ids: ids.slice(position), total: ids.length }),
      'Email/get': ({ ids }) => ({ list: ids.filter((id: string) => id !== 'gone').map(raw) }),
    })
    const [account] = await provider.connect()
    const page = await provider.query(account, { view: 'inbox' })
    const first = mergePages([{ accountId: account.id, position: 0, page }], 1)
    const rest = await provider.query(account, { view: 'inbox' }, first.next![account.id])
    expect([...first.items, ...rest.items].map((c) => c.id)).toEqual([
      'thread-a',
      'thread-b',
      'thread-c',
    ])
  })
  it('normalizes addresses without display names', async () => {
    const { provider } = fixture({
      'Email/get': () => ({
        list: [
          {
            ...raw('unnamed'),
            from: [{ email: 'sender@example.com', name: null }],
            to: [{ email: 'recipient@example.com', name: null }],
            cc: [{ email: 'cc@example.com' }],
            bcc: [{ email: 'bcc@example.com', name: null }],
            replyTo: [{ email: 'reply@example.com', name: null }],
          },
        ],
      }),
    })
    const [account] = await provider.connect()
    const [message] = await provider.messages(account, ['unnamed'])
    expect(message.from).toEqual([{ email: 'sender@example.com', name: '' }])
    expect(message.to).toEqual([{ email: 'recipient@example.com', name: '' }])
    expect(message.cc).toEqual([{ email: 'cc@example.com', name: '' }])
    expect(message.bcc).toEqual([{ email: 'bcc@example.com', name: '' }])
    expect(message.replyTo).toEqual([{ email: 'reply@example.com', name: '' }])
  })
  it('omits null optional attachment fields before forwarding through IPC', async () => {
    const { provider } = fixture({
      'Email/get': () => ({
        list: [
          {
            ...raw('forward'),
            bodyStructure: {
              type: 'multipart/mixed',
              subParts: [
                {
                  blobId: 'attachment-blob',
                  name: 'report.pdf',
                  type: 'application/pdf',
                  size: 42,
                  cid: null,
                  disposition: 'attachment',
                },
                {
                  blobId: 'inline-blob',
                  name: null,
                  type: 'image/png',
                  size: 12,
                  cid: 'logo@example.com',
                  disposition: null,
                },
              ],
            },
          },
        ],
      }),
    })
    const [account] = await provider.connect()
    const [message] = await provider.messages(account, ['forward'], true)
    expect(message.attachments).toEqual([
      {
        blobId: 'attachment-blob',
        name: 'report.pdf',
        type: 'application/pdf',
        size: 42,
        disposition: 'attachment',
      },
      {
        blobId: 'inline-blob',
        name: 'attachment',
        type: 'image/png',
        size: 12,
        cid: 'logo@example.com',
      },
    ])
    expect(
      ipcSchemas.stageRemoteAttachments.safeParse([account.id, message.attachments]).success,
    ).toBe(true)
  })
  it('keeps unnamed parts the server explicitly lists as attachments', async () => {
    const file = {
      blobId: 'file',
      type: 'application/pdf',
      size: 12,
      name: null,
      disposition: null,
    }
    const { provider } = fixture({
      'Email/get': () => ({
        list: [
          {
            ...raw('report'),
            bodyStructure: {
              type: 'multipart/mixed',
              subParts: [
                { blobId: 'body', type: 'text/plain' },
                { ...file, blobId: 'named', name: 'invoice.pdf' },
                file,
              ],
            },
            attachments: [{ ...file, blobId: 'named' }, file],
          },
        ],
      }),
    })
    const [account] = await provider.connect()
    const [message] = await provider.messages(account, ['report'], true)
    expect(message.attachments).toEqual([
      { blobId: 'named', type: 'application/pdf', size: 12, name: 'invoice.pdf' },
      { blobId: 'file', type: 'application/pdf', size: 12, name: 'attachment' },
    ])
  })
  it('sends with the name chosen in the app, falling back to the server identity name', async () => {
    const { provider } = fixture({
      'Identity/get': () => ({
        list: [{ id: 'i1', name: 'Server Name', email: 'user@example.com' }],
      }),
    })
    const [account] = await provider.connect()
    expect((await provider.identities(account))[0].name).toBe('Server Name')
    const [identity] = await provider.identities({ ...account, senderName: 'Jane Doe' })
    expect(identity).toMatchObject({ name: 'Jane Doe', email: 'user@example.com' })
  })
  it('passes full-history filters and page offsets to the server', async () => {
    const { provider, calls } = fixture()
    const [account] = await provider.connect()
    await provider.query(
      account,
      { view: 'all', text: 'invoice', from: 'vendor@example.com', hasAttachment: true },
      49_950,
    )
    const q = calls.find((c) => c.name === 'Email/query')!.args
    expect(q.position).toBe(49_950)
    expect(JSON.stringify(q.filter)).toContain('vendor@example.com')
    expect(JSON.stringify(q.filter)).toContain('invoice')
  })
  it('uses the JMAP mailbox exclusion filter for starred mail and search', async () => {
    const mailboxes = [
      { id: 'spam-id', role: 'junk' },
      { id: 'trash-id', role: 'trash' },
    ] as Parameters<typeof jmapFilter>[1]
    expect(jmapFilter({ view: 'starred' }, mailboxes)).toEqual({
      operator: 'AND',
      conditions: [{ inMailboxOtherThan: ['spam-id', 'trash-id'] }, { hasKeyword: '$flagged' }],
    })
    expect(jmapFilter({ view: 'all', text: 'invoice' }, mailboxes)).toEqual({
      operator: 'AND',
      conditions: [{ inMailboxOtherThan: ['spam-id', 'trash-id'] }, { text: 'invoice' }],
    })
    expect(jmapFilter({ view: 'all' }, [])).toEqual({})
  })
  it('recovers an HTML body from nested MIME parts when htmlBody is empty', async () => {
    const { provider } = fixture({
      'Email/get': () => ({
        list: [
          {
            ...raw('nested'),
            htmlBody: [{ type: 'text/html', partId: 'empty-part' }],
            bodyStructure: {
              type: 'multipart/alternative',
              subParts: [{ type: 'text/html', partId: 'html-part' }],
            },
            bodyValues: {
              'empty-part': { value: '   ' },
              'html-part': { value: '<p>Visible body</p>' },
            },
          },
        ],
      }),
    })
    const [account] = await provider.connect()
    expect((await provider.messages(account, ['nested'], true))[0].html).toBe('<p>Visible body</p>')
  })
  it('preserves plain-text formatting when JMAP lists the part in both body preferences', async () => {
    const text = readFileSync(new URL('./fixtures/plain-email.txt', import.meta.url), 'utf8')
    const part = { type: 'text/plain', partId: 'plain' }
    const { provider, fetch } = fixture({
      'Email/get': () => ({
        list: [
          {
            ...raw('plain'),
            textBody: [part],
            htmlBody: [part],
            bodyStructure: part,
            bodyValues: { plain: { value: text } },
          },
        ],
      }),
    })
    const [account] = await provider.connect()
    const [message] = await provider.messages(account, ['plain'], true)
    expect(message.text).toBe(text)
    expect(message.html).toContain('white-space:pre-wrap')
    expect(message.html).toContain('Hi,\n\nI&#39;m Bartek')
    expect(message.html).toContain('     _,\n__( `)&lt;\n\\____)')
    expect(message.html).toContain('<a href="https://watchgoose.com/open-source/">')
    expect(fetch.mock.calls.some(([url]) => String(url).includes('/download/'))).toBe(false)
  })
  it('renders mixed plain-text and HTML parts in their display order', async () => {
    const parts = [
      { type: 'text/plain', partId: 'intro' },
      { type: 'text/html', partId: 'html' },
      { type: 'text/plain', partId: 'signature' },
    ]
    const { provider } = fixture({
      'Email/get': () => ({
        list: [
          {
            ...raw('mixed'),
            htmlBody: parts,
            textBody: parts,
            bodyValues: {
              intro: { value: 'Hi,\n\nAn introduction.' },
              html: { value: '<p>A <strong>formatted</strong> body.</p>' },
              signature: { value: 'Kind regards,\nSender <sender@example.test>' },
            },
          },
        ],
      }),
    })
    const [account] = await provider.connect()
    const [message] = await provider.messages(account, ['mixed'], true)
    expect(message.html).toBe(
      '<div style="white-space:pre-wrap">Hi,\n\nAn introduction.</div>\n' +
        '<p>A <strong>formatted</strong> body.</p>\n' +
        '<div style="white-space:pre-wrap">Kind regards,\nSender &lt;sender@example.test&gt;</div>',
    )
  })
  it('keeps downloaded plain-text body parts formatted as plain text', async () => {
    const { provider, fetch } = fixture(
      {
        'Email/get': () => ({
          list: [
            {
              ...raw('plain-blob'),
              htmlBody: [{ type: 'text/plain', blobId: 'plain-blob', size: 30 }],
              bodyValues: {},
            },
          ],
        }),
      },
      'Hi,\n\nA downloaded plain body.',
    )
    const [account] = await provider.connect()
    const [message] = await provider.messages(account, ['plain-blob'], true)
    expect(message.html).toBe(
      '<div style="white-space:pre-wrap">Hi,\n\nA downloaded plain body.</div>',
    )
    expect(message.text).toBe('Hi,\n\nA downloaded plain body.')
    expect(
      fetch.mock.calls
        .filter(([url]) => String(url).includes('/download/'))
        .every(([url]) => String(url).includes('type=text%2Fplain')),
    ).toBe(true)
  })
  it('recovers a missing body value from its JMAP part blob', async () => {
    const { provider, fetch } = fixture(
      {
        'Email/get': () => ({
          list: [
            {
              ...raw('blob'),
              htmlBody: [{ type: 'text/html', blobId: 'body-blob', size: 21 }],
              bodyValues: {},
            },
          ],
        }),
      },
      '<p>Recovered body</p>',
    )
    const [account] = await provider.connect()
    expect((await provider.messages(account, ['blob'], true))[0].html).toBe('<p>Recovered body</p>')
    expect(fetch.mock.calls.some(([url]) => String(url).includes('/download/'))).toBe(true)
  })
  it('reads again, from its bytes, a body the server could not decode', async () => {
    const french = 'la référence est citée, le retourner dûment tamponné'
    // Flagged as RFC 8621 allows, or left with replacement characters as Stalwart does.
    for (const isEncodingProblem of [true, false]) {
      const { provider, fetch } = fixture(
        {
          'Email/get': () => ({
            list: [
              {
                ...raw('legacy'),
                htmlBody: [
                  { partId: '1', type: 'text/html', charset: 'us-ascii', blobId: 'b1', size: 60 },
                ],
                bodyValues: { 1: { value: '<p>la r\uFFFDf\uFFFDrence</p>', isEncodingProblem } },
              },
            ],
          }),
        },
        new Uint8Array(Buffer.from('<p>' + french + '</p>', 'latin1')),
      )
      const [account] = await provider.connect()
      const [message] = await provider.messages(account, ['legacy'], true)
      expect(message.html).toBe('<p>' + french + '</p>')
      expect(fetch.mock.calls.filter(([url]) => String(url).includes('/download/'))).toHaveLength(1)
    }
  })
  it('downloads no body the server decoded well', async () => {
    const { provider, fetch } = fixture({
      'Email/get': () => ({
        list: [
          {
            ...raw('fine'),
            htmlBody: [{ partId: '1', type: 'text/html', blobId: 'b1', size: 20 }],
            bodyValues: { 1: { value: '<p>Grüße</p>' } },
          },
        ],
      }),
    })
    const [account] = await provider.connect()
    expect((await provider.messages(account, ['fine'], true))[0].html).toBe('<p>Grüße</p>')
    expect(fetch.mock.calls.some(([url]) => String(url).includes('/download/'))).toBe(false)
  })
  it('decodes a downloaded body part in the charset its bytes are in', async () => {
    const body = (charset: string) => ({
      'Email/get': () => ({
        list: [
          {
            ...raw('blob'),
            htmlBody: [{ type: 'text/plain', charset, blobId: 'body-blob', size: 9 }],
            bodyValues: {},
          },
        ],
      }),
    })
    // RFC 8621 reports US-ASCII for a text part without a charset, which is often UTF-8 instead.
    const utf8 = fixture(body('us-ascii'), new Uint8Array(Buffer.from('Grüße')))
    const [a] = await utf8.provider.connect()
    expect((await utf8.provider.messages(a, ['blob'], true))[0].text).toBe('Grüße')
    const legacy = fixture(body('us-ascii'), new Uint8Array(Buffer.from('Grüße', 'latin1')))
    const [b] = await legacy.provider.connect()
    expect((await legacy.provider.messages(b, ['blob'], true))[0].text).toBe('Grüße')
  })
  it('surfaces per-object mutation failures', async () => {
    const { provider } = fixture()
    const [a] = await provider.connect()
    const result = await provider.update(a, { bad: { keywords: { $seen: true } } })
    expect(result.updated).toEqual([])
    expect(result.failures).toEqual(['bad: forbidden'])
  })
  it.each(['update', 'destroy'])(
    'retains confirmed %s results and stops if a later batch fails',
    async (operation) => {
      const { provider, calls } = fixture({
        'Email/set': ({ ifInState, update, destroy }) =>
          ifInState === 'start'
            ? {
                newState: 'next',
                ...(update ? { updated: { first: null } } : { destroyed: destroy }),
              }
            : { methodError: 'stateMismatch' },
      })
      const [account] = await provider.connect()
      provider.capabilities.maxObjectsInSet = 1
      const ids = ['first', 'second', 'third']
      const changes = Object.fromEntries(ids.map((id) => [id, { keywords: { $seen: true } }]))
      const result = await provider.update(
        account,
        operation === 'update' ? changes : {},
        operation === 'destroy' ? ids : [],
        'start',
      )
      expect(calls.map(({ args }) => args.ifInState)).toEqual(['start', 'next'])
      expect(result.updated).toEqual(['first'])
      expect(result.failures).toEqual([expect.stringContaining('Mail changed')])
    },
  )
  it('accepts same-origin discovery redirects and rejects cross-origin endpoints', async () => {
    const fetch = vi
      .fn()
      .mockResolvedValueOnce(new Response(null, { status: 302, headers: { location: '/session' } }))
      .mockResolvedValueOnce(Response.json(session))
    const p = new JmapProvider({
      serverUrl: 'https://mail.example',
      connectionId: 'c',
      name: '',
      authorization: 'test',
      fetch,
    })
    expect(await p.connect()).toHaveLength(1)
    expect(fetch.mock.calls[1][0]).toBe('https://mail.example/session')
    const foreign = new JmapProvider({
      serverUrl: 'https://mail.example',
      connectionId: 'c',
      name: '',
      authorization: 'test',
      fetch: vi
        .fn()
        .mockResolvedValue(Response.json({ ...session, apiUrl: 'https://elsewhere.example/api' })),
    })
    await expect(foreign.connect()).rejects.toThrow('another origin')
  })
  it('reports rate limits without automatically replaying writes', async () => {
    const fetch = vi
      .fn()
      .mockResolvedValueOnce(Response.json(session))
      .mockResolvedValueOnce(new Response(null, { status: 429, headers: { 'retry-after': '60' } }))
    const p = new JmapProvider({
      serverUrl: 'https://mail.example',
      connectionId: 'c',
      name: '',
      authorization: 'test',
      fetch,
    })
    const [a] = await p.connect()
    await expect(p.update(a, { m: { keywords: { $seen: true } } })).rejects.toMatchObject({
      code: 'rateLimit',
      retryAfter: 60,
    })
    await expect(p.update(a, { m: { keywords: { $seen: true } } })).rejects.toMatchObject({
      code: 'rateLimit',
    })
    expect(fetch).toHaveBeenCalledTimes(2)
  })
  it('uses the operation snapshot state and surfaces stale writes without retrying', async () => {
    const { provider, calls } = fixture({
      'Email/get': (args) => ({ list: args.ids.map(raw), state: 'snapshot' }),
    })
    const [account] = await provider.connect()
    await provider.messages(account, ['1'])
    const expected = provider.getStateToken(account)
    expect(expected).toBe('snapshot')
    await provider.update(account, { bad: { keywords: { $seen: true } } }, [], expected)
    expect(calls.find((c) => c.name === 'Email/set')!.args.ifInState).toBe('snapshot')
    const fetch = vi
      .fn()
      .mockResolvedValueOnce(Response.json(session))
      .mockResolvedValueOnce(
        Response.json({ methodResponses: [['error', { type: 'stateMismatch' }, 's']] }),
      )
    const stale = new JmapProvider({
      serverUrl: 'https://mail.example',
      connectionId: 'c',
      name: '',
      authorization: 'test',
      fetch,
    })
    const [a] = await stale.connect()
    await expect(
      stale.update(a, { m: { keywords: { $seen: true } } }, [], 'old'),
    ).rejects.toMatchObject({ code: 'stateMismatch' })
    expect(fetch).toHaveBeenCalledTimes(2)
  })
  it('translates typed changes into escaped JMAP patch paths', () => {
    expect(
      jmapPatch({ mailboxes: { inbox: false, 'custom/a~b': true }, keywords: { $seen: true } }),
    ).toEqual({
      'mailboxIds/inbox': null,
      'mailboxIds/custom~1a~0b': true,
      'keywords/$seen': true,
    })
  })
  it('recognizes only supported unsubscribe destinations', () => {
    expect(
      parseUnsubscribe('<https://list.example/unsubscribe>', 'List-Unsubscribe=One-Click'),
    ).toEqual({ url: 'https://list.example/unsubscribe', oneClick: true })
    expect(parseUnsubscribe('<javascript:alert(1)>')).toBeUndefined()
  })
  it.each([
    [undefined, undefined, undefined],
    [
      '<mailto:leave@list.example>',
      undefined,
      { url: 'mailto:leave@list.example', oneClick: false },
    ],
    [
      '<mailto:leave@list.example>,\r\n <https://list.example/unsubscribe>',
      'List-Unsubscribe=One-Click',
      { url: 'https://list.example/unsubscribe', oneClick: true },
    ],
  ])('opens conversations with raw unsubscribe headers (%s)', async (value, post, expected) => {
    const { provider, calls } = fixture({
      'Email/get': (args) => ({
        list: [
          {
            ...raw('newsletter'),
            textBody: [{ partId: 'text', type: 'text/plain' }],
            bodyValues: { text: { value: 'Newsletter content' } },
            ...Object.fromEntries(
              args.properties
                .filter((property: string) => property.startsWith('header:'))
                .map((property: string) => [
                  property,
                  {
                    'header:List-Unsubscribe': value ?? null,
                    'header:List-Unsubscribe-Post': post ?? null,
                  }[property],
                ]),
            ),
          },
        ],
      }),
    })
    const [account] = await provider.connect()
    const [message] = await provider.conversation(account, 'thread-newsletter')
    expect(message.text).toBe('Newsletter content')
    expect(message.unsubscribe).toEqual(expected)
    expect(calls.find((call) => call.name === 'Email/get')?.args.properties).toEqual(
      expect.arrayContaining(['header:List-Unsubscribe', 'header:List-Unsubscribe-Post']),
    )
    provider.dispose()
  })
  it('discovers bounded Autocrypt headers without requesting bodies or message blobs', async () => {
    const { provider, calls } = fixture({
      'Email/get': () => ({
        list: [
          {
            ...raw('key'),
            'header:Autocrypt:all': [
              'addr=sender@example.com; prefer-encrypt=mutual; keydata=YWJj',
            ],
          },
          { ...raw('wrong'), from: [{ email: 'other@example.com' }] },
        ],
      }),
    })
    const [account] = await provider.connect()
    const hints = await provider.encryptionHints(account, 'sender@example.com')
    expect(hints).toHaveLength(1)
    expect(Buffer.from(hints[0].headers).toString()).toContain('prefer-encrypt=mutual')
    const query = calls.find((call) => call.name === 'Email/query')!
    expect(query.args.limit).toBeLessThanOrEqual(40)
    const get = calls.find((call) => call.name === 'Email/get')!
    expect(get.args.properties).not.toContain('blobId')
    expect(get.args.properties).not.toContain('bodyValues')
    expect(get.args.fetchAllBodyValues).toBeUndefined()
    provider.dispose()
  })
})

describe('JMAP delivery confirmation', () => {
  const outgoing = {
    emailId: 'draft-id',
    messageId: 'message@example.com',
    envelope: { from: session.username, to: ['recipient@example.com'] },
  }
  const mailboxes = () => ({ list: ['sent', 'drafts'].map((role) => ({ id: role, role })) })
  it.each([
    [{}, 'submissionUncertain'],
    [{ created: { send: { id: {} } } }, 'submissionUncertain'],
    [{ notCreated: { send: { type: 'invalidRecipients' } } }, 'submissionRejected'],
  ] as const)('classifies a submission result of %j as %s', async (result, code) => {
    const { provider, calls } = fixture({
      'Mailbox/get': mailboxes,
      'EmailSubmission/set': () => result,
    })
    const [account] = await provider.connect()
    await expect(provider.submit(account, outgoing, 'i')).rejects.toMatchObject({ code })
    expect(calls.filter(({ name }) => name === 'EmailSubmission/set')).toHaveLength(1)
  })
  it('keeps a send unconfirmed if the response ends mid-JSON', async () => {
    const fetch = vi
      .fn()
      .mockResolvedValueOnce(Response.json(session))
      .mockResolvedValueOnce(
        Response.json({ methodResponses: [['Mailbox/get', mailboxes(), 'm']] }),
      )
      .mockResolvedValueOnce(new Response('{"methodResponses":['))
    const { provider } = fixture({}, undefined, { fetch })
    const [account] = await provider.connect()
    await expect(provider.submit(account, outgoing, 'i')).rejects.toMatchObject({
      code: 'submissionUncertain',
    })
    expect(fetch).toHaveBeenCalledTimes(3)
  })
  it('requires a submission record to confirm delivery even when the message is in Sent', async () => {
    const ids: string[] = []
    const { provider, calls } = fixture({
      'EmailSubmission/query': () => ({ ids }),
      'Mailbox/get': mailboxes,
      'Email/get': () => ({ list: [{ ...raw(outgoing.emailId), mailboxIds: { sent: true } }] }),
    })
    const [account] = await provider.connect()
    expect(await provider.submissionExists(account, outgoing)).toBe(false)
    expect(calls[0].args.filter).toEqual({ emailIds: [outgoing.emailId] })
    ids.push('')
    expect(await provider.submissionExists(account, outgoing)).toBe(false)
    ids[0] = 'submission-id'
    expect(await provider.submissionExists(account, outgoing)).toBe(true)
  })
})

describe('JMAP list codes and links', () => {
  const rows: Record<string, any> = {
    code: {
      subject: 'Sign in to Example',
      textBody: [{ partId: '1', type: 'text/plain' }],
      bodyValues: { 1: { value: 'Your verification code is 482913.\nIt expires soon.' } },
    },
    link: {
      subject: 'Your account',
      textBody: [{ partId: '1', type: 'text/html' }],
      bodyValues: {
        1: {
          value:
            '<p>Hi</p><a href="https://example.com/verify?token=9f8e7d">Verify email address</a>',
        },
      },
    },
    cut: {
      subject: 'Your account',
      textBody: [{ partId: '1', type: 'text/plain' }],
      bodyValues: { 1: { value: 'Your verification code is 4829', isTruncated: true } },
    },
    preview: { subject: 'Hello', preview: 'Your verification code is 731904. Thanks' },
    draft: {
      subject: 'Your verification code: 482913',
      keywords: { $draft: true },
      textBody: [],
      bodyValues: {},
    },
  }
  const ids = Object.keys(rows)
  const list = () =>
    fixture(
      {
        'Email/query': () => ({ ids, total: ids.length }),
        'Email/get': (args) => ({
          list: args.ids.map((id: string) => ({
            ...raw(id),
            ...(args.properties.includes('bodyValues') ? rows[id] : { subject: rows[id].subject }),
            ...(rows[id].preview ? { preview: rows[id].preview } : {}),
            ...(rows[id].keywords ? { keywords: rows[id].keywords } : {}),
          })),
        }),
      },
      undefined,
      { detectAuth },
    )
  it('reads each row’s opening text in the request that loads the page', async () => {
    const { provider, calls } = list()
    const [account] = await provider.connect()
    const page = await provider.query(account, { view: 'inbox' })
    const gets = calls.filter((c) => c.name === 'Email/get')
    expect(gets).toHaveLength(2)
    expect(gets[0].args).toMatchObject({
      ids,
      fetchTextBodyValues: true,
      maxBodyValueBytes: 4096,
    })
    expect(gets[0].args.fetchAllBodyValues).toBeUndefined()
    // The rest of each thread is fetched without any body text.
    expect(gets[1].args.fetchTextBodyValues).toBeUndefined()
    expect(gets[1].args.properties).not.toContain('bodyValues')
    expect(Object.fromEntries(page.items.map((c) => [c.messages[0].id, c.auth]))).toEqual({
      code: { messageId: 'code', candidate: { type: 'code', value: '482913' } },
      link: {
        messageId: 'link',
        candidate: {
          type: 'link',
          value: 'https://example.com/verify?token=9f8e7d',
          action: 'verifyEmail',
        },
      },
      // A value reaching the end of cut-off text may be incomplete.
      cut: { messageId: 'cut' },
      preview: { messageId: 'preview', candidate: { type: 'code', value: '731904' } },
      draft: { messageId: 'draft' },
    })
  })
  it('requests no opening text without a detector', async () => {
    const { provider, calls } = fixture()
    const [account] = await provider.connect()
    const page = await provider.query(account, { view: 'inbox' })
    expect(calls.find((c) => c.name === 'Email/get')?.args.fetchTextBodyValues).toBeUndefined()
    expect(page.items[0].auth).toBeUndefined()
  })
})

describe('JMAP request budget', () => {
  const thread = (emailIds: string[]) => ({
    'Thread/get': (args: any) => ({ list: args.ids.map((id: string) => ({ id, emailIds })) }),
  })
  const body = (id: string, overrides: Record<string, unknown> = {}) => ({
    ...raw(id),
    bodyStructure: { partId: '1', type: 'text/plain' },
    textBody: [{ partId: '1', type: 'text/plain' }],
    htmlBody: [{ partId: '1', type: 'text/plain' }],
    bodyValues: { '1': { value: 'Hello ' + id, isTruncated: false } },
    'header:Autocrypt:all': [' addr=sender@example.com; keydata=\r\n AAAA'],
    ...overrides,
  })
  it('opens a conversation in one request and needs no source for plain messages', async () => {
    const { provider, fetch, calls } = fixture({
      ...thread(['a', 'b']),
      'Email/get': (args) => ({ list: args.ids.map((id: string) => body(id)) }),
    })
    const [account] = await provider.connect()
    fetch.mockClear()
    const messages = await provider.conversation(account, 'thread-a')
    expect(fetch).toHaveBeenCalledTimes(1)
    expect(calls.find((c) => c.name === 'Email/get')!.args.ids).toEqual(['a', 'b'])
    expect(messages.map((m) => m.text)).toEqual(['Hello a', 'Hello b'])
    expect(new TextDecoder().decode(messages[0].plainSource)).toBe(
      'Content-Type: text/plain\r\nAutocrypt: addr=sender@example.com; keydata= AAAA\r\n\r\n',
    )
  })
  it('keeps the full source for messages that are or may be signed or encrypted', async () => {
    const cases: Record<string, Record<string, unknown>> = {
      signed: {
        bodyStructure: {
          type: 'multipart/signed',
          subParts: [
            { partId: '1', type: 'text/plain' },
            { partId: '2', type: 'application/pgp-signature' },
          ],
        },
      },
      encrypted: { bodyStructure: { type: 'multipart/encrypted', subParts: [] } },
      armored: {
        bodyValues: { '1': { value: '-----BEGIN PGP MESSAGE-----\nabc', isTruncated: false } },
      },
      truncated: { bodyValues: { '1': { value: 'Long', isTruncated: true } } },
      textAttachment: {
        bodyStructure: {
          type: 'multipart/mixed',
          subParts: [
            { partId: '1', type: 'text/plain' },
            { partId: '2', type: 'text/plain', name: 'notes.txt', disposition: 'attachment' },
          ],
        },
      },
      keyFile: {
        bodyStructure: {
          type: 'multipart/mixed',
          subParts: [
            { partId: '1', type: 'text/plain' },
            {
              partId: '2',
              type: 'application/octet-stream',
              name: 'message.asc',
              'header:Content-Transfer-Encoding:asText': 'base64',
            },
          ],
        },
      },
      // Any part not sent as base64 could carry armor as plain text, whatever its type.
      binaryBody: {
        bodyStructure: { partId: '2', type: 'application/octet-stream' },
        bodyValues: {},
      },
      quotedAttachment: {
        bodyStructure: {
          type: 'multipart/mixed',
          subParts: [
            { partId: '1', type: 'text/plain' },
            {
              partId: '2',
              type: 'application/pdf',
              name: 'a.pdf',
              'header:Content-Transfer-Encoding:asText': 'quoted-printable',
            },
          ],
        },
      },
    }
    const { provider } = fixture({
      ...thread(Object.keys(cases)),
      'Email/get': (args) => ({ list: args.ids.map((id: string) => body(id, cases[id])) }),
    })
    const [account] = await provider.connect()
    const messages = await provider.conversation(account, 'thread')
    expect(messages.filter((m) => m.plainSource).map((m) => m.id)).toEqual([])
  })
  it('needs no source for attachments sent as base64', async () => {
    const { provider } = fixture({
      ...thread(['a']),
      'Email/get': (args) => ({
        list: args.ids.map((id: string) =>
          body(id, {
            bodyStructure: {
              type: 'multipart/mixed',
              subParts: [
                { partId: '1', type: 'text/plain' },
                {
                  partId: '2',
                  type: 'image/png',
                  name: 'dot.png',
                  'header:Content-Transfer-Encoding:asText': ' Base64 ',
                },
              ],
            },
          }),
        ),
      }),
    })
    const [account] = await provider.connect()
    const [message] = await provider.conversation(account, 'thread-a')
    expect(new TextDecoder().decode(message.plainSource)).toMatch(/^Content-Type: multipart\/mixed/)
  })
  it('splits a combined request the server finds too large into separate ones', async () => {
    const { provider, calls } = fixture({
      'Email/query': () => ({ ids: ['1'], total: 1 }),
      ...thread(['1', '2', '3']),
      'Email/get': (args) =>
        args.ids.length > 2
          ? { methodError: 'requestTooLarge' }
          : { list: args.ids.map((id: string) => ({ ...raw(id), threadId: 'thread-1' })) },
    })
    const [account] = await provider.connect()
    const session = { ...account }
    // A server allowing two objects per get must still get every message of the thread.
    ;(provider as any).capabilities.maxObjectsInGet = 2
    const page = await provider.query(session, { view: 'inbox' })
    expect(page.items[0].messages.map((m) => m.id).sort()).toEqual(['1', '2', '3'])
    expect(page.items[0].count).toBe(3)
    expect(calls.filter((c) => c.name === 'Email/get').every((c) => c.args.ids.length <= 3)).toBe(
      true,
    )
  })
  it('splits combined requests for a server that accepts fewer calls per request', async () => {
    const perRequest: number[] = []
    const limited = (status: 'advertised' | 'refused') => {
      const fetch = vi.fn(async (_url: any, init?: RequestInit) => {
        if (!init?.body)
          return Response.json({
            ...session,
            capabilities: {
              ...session.capabilities,
              [core]: {
                maxObjectsInGet: 100,
                ...(status === 'advertised' ? { maxCallsInRequest: 1 } : {}),
              },
            },
          })
        const request = JSON.parse(String(init.body))
        perRequest.push(request.methodCalls.length)
        if (request.methodCalls.length > 1)
          return Response.json(
            { type: 'urn:ietf:params:jmap:error:limit', limit: 'maxCallsInRequest', status: 400 },
            { status: 400 },
          )
        const [name, args, tag] = request.methodCalls[0]
        const response =
          name === 'Mailbox/get'
            ? { list: [{ id: 'inbox', name: 'Inbox', role: 'inbox', myRights: {} }] }
            : name === 'Email/query'
              ? { ids: ['1'], total: 1 }
              : name === 'Thread/get'
                ? { list: args.ids.map((id: string) => ({ id, emailIds: ['1', '2'] })) }
                : {
                    list: args.ids.map((id: string) => ({ ...raw(id), threadId: 'thread-1' })),
                  }
        return Response.json({ methodResponses: [[name, response, tag]] })
      })
      return new JmapProvider({
        serverUrl: 'https://mail.example',
        connectionId: 'c',
        name: '',
        authorization: 'test',
        fetch: fetch as unknown as typeof globalThis.fetch,
      })
    }
    for (const status of ['advertised', 'refused'] as const) {
      perRequest.length = 0
      const provider = limited(status)
      const [account] = await provider.connect()
      const page = await provider.query(account, { view: 'inbox' })
      expect(page.items[0].messages.map((m) => m.id).sort()).toEqual(['1', '2'])
      expect(await provider.conversationMetadata(account, ['thread-1'])).toHaveLength(2)
      const hints = await provider.encryptionHints(account, 'sender@example.com')
      expect(hints.map((hint) => hint.message.id)).toEqual(['1'])
      // An advertised limit is honored before sending; a refused request is split after.
      expect(perRequest.filter((n) => n > 1)).toHaveLength(status === 'advertised' ? 0 : 3)
    }
  })
  it('loads the threads of a mutation in one request', async () => {
    const { provider, fetch } = fixture(thread(['a', 'b']))
    const [account] = await provider.connect()
    fetch.mockClear()
    const messages = await provider.conversationMetadata(account, ['thread-a'])
    expect(fetch).toHaveBeenCalledTimes(1)
    expect(messages.map((m) => m.id)).toEqual(['a', 'b'])
    expect(messages.every((m) => m.plainSource === undefined)).toBe(true)
  })
  it('reads the account and state of each change the server announces', () => {
    expect(
      stateChanges(
        'event: state\ndata: {"@type":"StateChange","changed":{"a":{"Email":"s2","Mailbox":"m"},"b":{"Mailbox":"m"}}}',
        'c',
      ),
    ).toEqual([
      { type: 'changed', accountId: JSON.stringify(['c', 'a']), emailState: 's2' },
      { type: 'changed', accountId: JSON.stringify(['c', 'b']) },
    ])
    expect(stateChanges('event: state\ndata: {not json', 'c')).toEqual([{ type: 'changed' }])
    expect(stateChanges('event: ping\ndata: {"interval":30}', 'c')).toEqual([])
  })
  it('keeps state changes separate when CRLF line endings straddle stream chunks', async () => {
    const stream = new ReadableStream({
      start(controller) {
        const encoder = new TextEncoder()
        for (const chunk of [
          'event: state\r\ndata: {"@type":"StateChange","changed":{"a":{"Email":"s1"}}}\r\n\r',
          '\nevent: state\r\ndata: {"@type":"StateChange","changed":{"a":{"Email":"s2"}}}\r\n\r\n',
        ])
          controller.enqueue(encoder.encode(chunk))
        controller.close()
      },
    })
    const fetch = vi
      .fn()
      .mockResolvedValueOnce(
        Response.json({ ...session, eventSourceUrl: 'https://mail.example/events' }),
      )
      .mockResolvedValueOnce(new Response(stream))
    const { provider } = fixture({}, undefined, { fetch })
    await provider.connect()
    const listener = vi.fn()
    provider.subscribe(listener)
    try {
      await vi.waitFor(() => expect(listener).toHaveBeenCalledTimes(2))
      expect(listener.mock.calls.map(([event]) => event.emailState)).toEqual(['s1', 's2'])
    } finally {
      provider.dispose()
    }
  })
})
describe('JMAP request pacing', () => {
  const connected = async (
    respond: (body: any, count: number) => Response | Promise<Response>,
    options: Partial<JmapOptions> = {},
    limits: Record<string, unknown> = {},
  ) => {
    let count = 0
    const fetch = vi.fn(async (_url: any, init?: RequestInit) => {
      if (!init?.body)
        return Response.json({
          ...session,
          capabilities: { ...session.capabilities, [core]: { ...limits, maxObjectsInGet: 100 } },
        })
      return respond(JSON.parse(String(init.body)), ++count)
    })
    const provider = new JmapProvider({
      serverUrl: 'https://mail.example',
      connectionId: 'c',
      name: '',
      authorization: 'test',
      fetch: fetch as unknown as typeof globalThis.fetch,
      ...options,
    })
    const [account] = await provider.connect()
    fetch.mockClear()
    return { provider, account, fetch }
  }
  const ok = (body: any) =>
    Response.json({
      methodResponses: body.methodCalls.map(([name, , tag]: any) => [name, { list: [] }, tag]),
    })
  it('never has more requests in flight than the server allows, and runs urgent ones first', async () => {
    let inFlight = 0,
      most = 0
    const started: string[] = []
    const gates: (() => void)[] = []
    let lane: 'interactive' | 'normal' | 'background' = 'normal'
    const { provider, account } = await connected(
      async (body) => {
        started.push(body.methodCalls[0][1].accountId + ':' + body.methodCalls[0][2])
        inFlight++
        most = Math.max(most, inFlight)
        await new Promise<void>((resolve) => gates.push(resolve))
        inFlight--
        return ok(body)
      },
      { priority: () => lane },
      { maxConcurrentRequests: 2 },
    )
    const get = (tag: string) =>
      provider.call([['Mailbox/get', { accountId: account.remoteId }, tag]])
    const running = [get('first'), get('second')]
    lane = 'background'
    const background = get('background')
    lane = 'normal'
    const normal = get('normal')
    lane = 'interactive'
    const interactive = get('interactive')
    await vi.waitFor(() => expect(gates).toHaveLength(2))
    while (gates.length) {
      gates.shift()!()
      await new Promise((resolve) => setTimeout(resolve, 5))
    }
    await Promise.all([...running, background, normal, interactive])
    expect(most).toBe(2)
    expect(started.map((s) => s.split(':')[1])).toEqual([
      'first',
      'second',
      'interactive',
      'normal',
      'background',
    ])
  })
  it('quietly waits out a short pause before repeating a read', async () => {
    const { provider, account, fetch } = await connected((body, count) =>
      count === 1 ? new Response(null, { status: 429, headers: { 'retry-after': '1' } }) : ok(body),
    )
    const started = Date.now()
    await provider.mailboxes(account)
    expect(fetch).toHaveBeenCalledTimes(2)
    expect(Date.now() - started).toBeGreaterThanOrEqual(900)
  })
  it('reports a longer pause with its length, from Retry-After or the RateLimit reset', async () => {
    const { provider, account, fetch } = await connected(
      () => new Response(null, { status: 429, headers: { ratelimit: '"requests";r=0;t=42' } }),
    )
    await expect(provider.mailboxes(account)).rejects.toMatchObject({
      code: 'rateLimit',
      retryAfter: 42,
      message: 'The mail server asked inlark to pause. Try again in 42 seconds.',
    })
    // Nothing is sent while the pause lasts.
    await expect(provider.mailboxes(account)).rejects.toMatchObject({ code: 'rateLimit' })
    expect(fetch).toHaveBeenCalledTimes(1)
  })
  it('repeats a read turned away for too many at once, and never calls it an outage', async () => {
    const limit = () =>
      Response.json(
        {
          type: 'urn:ietf:params:jmap:error:limit',
          limit: 'maxConcurrentRequests',
          status: 400,
        },
        { status: 400 },
      )
    const busyOnce = await connected((body, count) => (count === 1 ? limit() : ok(body)))
    await busyOnce.provider.mailboxes(busyOnce.account)
    expect(busyOnce.fetch).toHaveBeenCalledTimes(2)
    const busy = await connected(limit)
    await expect(busy.provider.mailboxes(busy.account)).rejects.toMatchObject({
      code: 'rateLimit',
    })
    expect(busy.fetch).toHaveBeenCalledTimes(3)
    const write = await connected(limit)
    await expect(
      write.provider.update(write.account, { m: { keywords: { $seen: true } } }),
    ).rejects.toMatchObject({ code: 'rateLimit' })
    expect(write.fetch).toHaveBeenCalledTimes(1)
  })
  it('never sends a message again after the server turned it away', async () => {
    const { provider, fetch } = await connected(
      () => new Response(null, { status: 429, headers: { 'retry-after': '1' } }),
    )
    await expect(
      provider.call(
        [['EmailSubmission/set', { accountId: 'a', create: { send: { emailId: 'm' } } }, 's']],
        true,
      ),
    ).rejects.toMatchObject({ code: 'rateLimit' })
    expect(fetch).toHaveBeenCalledTimes(1)
  })
})
