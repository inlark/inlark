import { describe, it, expect } from 'vitest'
import {
  accountKey,
  unlinkedServerDrafts,
  scopeKey,
  conversationFromMessages,
  mergePages,
  replyRecipients,
  replyTarget,
  editableAddress,
  parseAddresses,
  mailtoDraft,
  draftSchema,
  sendDraftSchema,
  isValidRecipientEmail,
  ipcSchemas,
  defaultSettings,
  identityKey,
  identitySignature,
  settingsSchema,
  appearanceSchema,
  nextAccountColor,
  accountColors,
  type Message,
  type Draft,
} from '../packages/core/src'
export const message = (overrides: Partial<Message> = {}): Message => ({
  id: 'message',
  accountId: 'account',
  threadId: 'thread',
  subject: 'Hello',
  from: [{ name: 'Friend', email: 'friend@example.com' }],
  to: [{ name: 'Me', email: 'me@example.com' }],
  cc: [],
  bcc: [],
  replyTo: [],
  receivedAt: '2026-09-23T10:00:00Z',
  preview: 'Hello',
  keywords: {},
  mailboxIds: { inbox: true },
  size: 100,
  hasAttachment: false,
  ...overrides,
})
export const draft = (overrides: Partial<Draft> = {}): Draft => ({
  id: 'fb4c0a00-254f-4fb1-965e-96d56ca9ef17',
  accountId: 'account',
  identityId: 'identity',
  to: [{ name: 'Friend', email: 'friend@example.com' }],
  cc: [],
  bcc: [],
  subject: 'Hello',
  html: '<p>Hello</p>',
  text: 'Hello',
  attachments: [],
  updatedAt: '2026-09-23T10:00:00.000Z',
  status: 'local',
  ...overrides,
})
describe('mail domain', () => {
  it('rejects locked draft placeholders at every write boundary', () => {
    const editable = draft({ encryption: 'encrypt' })
    for (const method of ['saveDraft', 'syncDraft', 'send', 'holdSend'] as const) {
      expect(ipcSchemas[method].safeParse([editable]).success, method).toBe(true)
      expect(ipcSchemas[method].safeParse([{ ...editable, locked: true }]).success, method).toBe(
        false,
      )
    }
  })
  it('waits for complete recipients before requesting encryption readiness', () => {
    for (const email of [
      'paul',
      'paul@',
      'paul@blinkdisk.',
      'paul@blinkdisk.c',
      'paul@blinkdisk.com',
      '.paul@blinkdisk.com',
      'paul..test@blinkdisk.com',
      'paul+test@blinkdisk.com',
    ]) {
      const valid = isValidRecipientEmail(email)
      expect(
        ipcSchemas.encryptionReadiness.safeParse(['account', 'identity', [email]]).success,
      ).toBe(valid)
      expect(sendDraftSchema.safeParse(draft({ to: [{ name: '', email }] })).success).toBe(valid)
    }
    expect(isValidRecipientEmail('paul@blinkdisk.c')).toBe(false)
    expect(isValidRecipientEmail('paul@blinkdisk.com')).toBe(true)
  })
  it('keeps identical remote IDs in different connections and accounts separate', () => {
    const a = accountKey('connection-a', 'same'),
      b = accountKey('connection-b', 'same')
    expect(scopeKey(a, 'same')).not.toBe(scopeKey(b, 'same'))
    expect(scopeKey('a,b', 'c')).not.toBe(scopeKey('a', 'b,c'))
  })
  it('offers every remote draft version without opening a related sent message', () => {
    const local = message({ id: 'local', keywords: { $draft: true } })
    const conflict = message({ id: 'conflict', keywords: { $draft: true } })
    const sent = message({ id: 'sent', keywords: { $seen: true } })
    const other = message({ id: 'local', accountId: 'other', keywords: { $draft: true } })
    const conversations = [
      conversationFromMessages('account', 'thread', [sent, local, conflict]),
      conversationFromMessages('other', 'thread', [other]),
    ]
    expect(
      unlinkedServerDrafts(conversations, [draft({ serverId: 'local' })]).map((m) =>
        scopeKey(m.accountId, m.id),
      ),
    ).toEqual([scopeKey('account', 'conflict'), scopeKey('other', 'local')])
  })
  it('replies to the newest sent or received message, never to an unsent draft', () => {
    const first = message({ id: 'first' })
    const answer = message({ id: 'answer', receivedAt: '2026-09-23T11:00:00Z' })
    const reply = message({
      id: 'reply',
      receivedAt: '2026-09-23T12:00:00Z',
      keywords: { $draft: true, $seen: true },
    })
    expect(replyTarget([first, answer, reply])?.id).toBe('answer')
    expect(replyTarget([reply])).toBeUndefined()
  })
  it('lists only the people who wrote, not the author of an unsent draft', () => {
    const received = message({ id: 'received' })
    const reply = message({
      id: 'reply',
      from: [{ name: 'Me', email: 'me@example.com' }],
      receivedAt: '2026-09-23T12:00:00Z',
      keywords: { $draft: true, $seen: true },
    })
    expect(
      conversationFromMessages('account', 'thread', [received, reply]).from.map((a) => a.email),
    ).toEqual(['friend@example.com'])
    expect(conversationFromMessages('account', 'thread', [reply]).from.map((a) => a.email)).toEqual(
      ['me@example.com'],
    )
  })
  it('merges pages without skipping unconsumed messages from another account', () => {
    const conv = (a: string, id: string, time: string) =>
      conversationFromMessages(a, id, [message({ accountId: a, threadId: id, receivedAt: time })])
    const page = mergePages(
      [
        {
          accountId: 'a',
          position: 0,
          page: {
            items: [
              conv('a', 'a1', '2026-09-23T11:00:00Z'),
              conv('a', 'a2', '2026-09-23T09:00:00Z'),
            ],
            total: 2,
          },
        },
        {
          accountId: 'b',
          position: 0,
          page: {
            items: [
              conv('b', 'b1', '2026-09-23T10:00:00Z'),
              conv('b', 'b2', '2026-09-23T08:00:00Z'),
            ],
            total: 2,
          },
        },
      ],
      2,
    )
    expect(page.items.map((c) => c.id)).toEqual(['a1', 'b1'])
    expect(page.next).toEqual({ a: 1, b: 1 })
  })
  it('consumes a prefix of each provider page when timestamps tie', () => {
    const newer = conversationFromMessages('a', 'first', [
      message({ accountId: 'a', receivedAt: '2026-09-23T11:00:00Z' }),
    ])
    const tied = ['z', 'a'].map((id) =>
      conversationFromMessages('b', id, [message({ accountId: 'b', threadId: id })]),
    )
    const page = mergePages(
      [
        { accountId: 'a', position: 0, page: { items: [newer], total: 1 } },
        { accountId: 'b', position: 0, page: { items: tied, total: 2 } },
      ],
      2,
    )
    expect(page.items.map((c) => c.id)).toEqual(['first', 'z'])
    expect(tied.slice(page.next!.b).map((c) => c.id)).toEqual(['a'])
  })
  it('advances past missing rows when the whole provider page has been consumed', () => {
    const item = conversationFromMessages('a', 'one', [message({ accountId: 'a' })])
    const page = mergePages(
      [{ accountId: 'a', position: 5, page: { items: [item], total: 10, next: 7 } }],
      2,
    )
    expect(page.next).toEqual({ a: 7 })
  })
  it('advances a vanished page before ranking other accounts against its unseen mail', () => {
    const item = conversationFromMessages('a', 'one', [message({ accountId: 'a' })])
    const page = mergePages(
      [
        { accountId: 'a', position: 5, page: { items: [item], total: 6 } },
        { accountId: 'b', position: 0, page: { items: [], total: 10, next: 2 } },
      ],
      2,
    )
    expect(page.items).toEqual([])
    expect(page.next).toEqual({ a: 5, b: 2 })
  })
  it('waits for a capped provider before appending older mail from another account', () => {
    const at = (accountId: string, hour: string) =>
      conversationFromMessages(accountId, hour, [
        message({ accountId, receivedAt: '2026-09-23T' + hour + ':00:00Z' }),
      ])
    const a = [at('a', '11'), at('a', '10')]
    const b = [at('b', '12'), at('b', '09')]
    const load = (cursor: Record<string, number> = { a: 0, b: 0 }) =>
      mergePages(
        [
          {
            accountId: 'a',
            position: cursor.a,
            page: {
              items: a.slice(cursor.a, cursor.a + 1),
              total: 2,
              next: cursor.a ? undefined : 1,
            },
          },
          { accountId: 'b', position: cursor.b, page: { items: b.slice(cursor.b), total: 2 } },
        ],
        3,
      )
    const first = load()
    expect(first.next).toEqual({ a: 1, b: 1 })
    const second = load(first.next)
    expect([...first.items, ...second.items].map((c) => c.id)).toEqual(['12', '11', '10', '09'])
    expect(second.next).toBeUndefined()
  })
  it('compares instants across timestamp formats and keeps provider order on exact ties', () => {
    const at = (accountId: string, id: string, fraction: string) =>
      conversationFromMessages(accountId, id, [
        message({ accountId, receivedAt: '2026-09-23T10:00:00' + fraction + 'Z' }),
      ])
    const a = [at('a', 'newest', '.500'), at('a', 'tie-1', '.000'), at('a', 'tie-2', '')]
    const b = [at('b', 'tie-3', '')]
    const page = mergePages(
      [
        { accountId: 'a', position: 0, page: { items: a, total: 3 } },
        { accountId: 'b', position: 0, page: { items: b, total: 1 } },
      ],
      2,
    )
    expect(page.items.map((c) => c.id)).toEqual(['newest', 'tie-1'])
    expect(page.next).toEqual({ a: 2, b: 0 })
  })
  it('derives unread/starred state from the entire conversation', () => {
    const c = conversationFromMessages('a', 't', [
      message({ keywords: { $seen: true }, receivedAt: '2026-09-23T12:00:00Z' }),
      message({ keywords: { $flagged: true }, receivedAt: '2026-09-22T12:00:00Z' }),
    ])
    expect(c.unread).toBe(true)
    expect(c.starred).toBe(true)
    expect(c.count).toBe(2)
  })
  it('selects the receiving identity and excludes own aliases from reply-all', () => {
    const m = message({
      to: [
        { name: '', email: 'alias@example.com' },
        { name: '', email: 'colleague@example.com' },
      ],
      cc: [{ name: '', email: 'me@example.com' }],
    })
    const result = replyRecipients(
      m,
      [
        { id: 'main', accountId: 'account', name: 'Me', email: 'me@example.com' },
        { id: 'alias', accountId: 'account', name: 'Me', email: 'alias@example.com' },
      ],
      'replyAll',
    )
    expect(result.identity?.id).toBe('alias')
    expect(result.cc.map((a) => a.email)).toEqual(['colleague@example.com'])
  })
  it('keeps the original sending alias on replies to sent mail, but not forwards', () => {
    const main = { accountId: 'account', id: 'main', name: 'Me', email: 'me@example.com' }
    const alias = { ...main, id: 'alias', email: 'sales@example.com' }
    const sent = message({
      from: [{ name: 'Me', email: 'Sales@example.com' }],
      to: [{ name: 'Friend', email: 'friend@example.com' }],
      mailboxIds: { sent: true },
    })
    for (const kind of ['reply', 'replyAll'] as const) {
      const recipients = replyRecipients(sent, [main, alias], kind)
      expect(recipients.identity).toBe(alias)
      expect(recipients.to).toEqual(sent.to)
      expect(recipients.cc).toEqual([])
    }
    expect(replyRecipients(sent, [main, alias], 'forward').identity).toBe(main)
    expect(replyRecipients(sent, [main], 'reply').identity).toBe(main)
    const copied = { ...sent, cc: [main] }
    expect(replyRecipients(copied, [main, alias], 'reply').identity).toBe(main)
  })
  it('uses each reply address only once across Reply-To, To and Cc', () => {
    const me = { accountId: 'account', id: 'main', name: 'Me', email: 'me@example.com' }
    const first = { name: 'Maya', email: 'maya@example.com' }
    const duplicate = { name: '', email: 'Maya@example.com' }
    const received = message({ replyTo: [first, duplicate], cc: [duplicate] })
    const sent = message({ from: [me], to: [first, duplicate], cc: [duplicate] })
    for (const original of [received, sent]) {
      expect(replyRecipients(original, [me], 'replyAll')).toMatchObject({ to: [first], cc: [] })
    }
  })
  it('parses quoted recipient names and mailto fields', () => {
    expect(parseAddresses('"Chen, Maya" <maya@example.com>; alex@example.com')).toEqual([
      { name: 'Chen, Maya', email: 'maya@example.com' },
      { name: '', email: 'alex@example.com' },
    ])
    expect(
      mailtoDraft('mailto:a@example.com?subject=Hello%20world&body=Line%201%0ALine%202').text,
    ).toBe('Line 1\nLine 2')
  })
  it('keeps recipient chips intact when editing display names with punctuation', () => {
    const addresses = [
      { name: 'Chen, Maya', email: 'maya@example.com' },
      { name: 'Robin "Bob"; <Support> \\ EU', email: 'robin@example.com' },
      { name: 'Mia', email: 'mia@example.com' },
      { name: '', email: 'alex@example.com' },
    ]
    expect(parseAddresses(addresses.map(editableAddress).join('; '))).toEqual(addresses)
  })
  it('autosaves incomplete addresses but disallows sending them', () => {
    const incomplete = draft({ to: [{ name: '', email: 'typing@' }] })
    expect(draftSchema.safeParse(incomplete).success).toBe(true)
    expect(sendDraftSchema.safeParse(incomplete).success).toBe(false)
    expect(sendDraftSchema.safeParse(draft()).success).toBe(true)
  })
})

describe('five-account pagination acceptance fixture', () => {
  it('visits 250,000 distinct conversations in globally descending order with bounded per-account windows', () => {
    const count = 50_000,
      accounts = ['a', 'b', 'c', 'd', 'e']
    let cursor: Record<string, number> | undefined
    let seen = 0
    let previous = '9999'
    const ids = new Set<string>()
    do {
      const pages = accounts
        .filter((a) => !cursor || a in cursor)
        .map((a, accountIndex) => {
          const position = cursor?.[a] || 0
          const items = Array.from({ length: Math.min(50, count - position) }, (_, offset) => {
            const index = position + offset,
              time = new Date(
                Date.UTC(2026, 8, 23) - index * 60_000 - accountIndex * 1000,
              ).toISOString()
            return conversationFromMessages(a, String(index), [
              message({ accountId: a, threadId: String(index), receivedAt: time }),
            ])
          })
          return {
            accountId: a,
            position,
            page: { items, total: count, next: position + 50 < count ? position + 50 : undefined },
          }
        })
      const page = mergePages(pages, 50)
      for (const item of page.items) {
        expect(item.receivedAt <= previous).toBe(true)
        previous = item.receivedAt
        ids.add(item.key)
      }
      seen += page.items.length
      cursor = page.next
    } while (cursor)
    expect(seen).toBe(250_000)
    expect(ids.size).toBe(250_000)
  }, 15000)
})

describe('account appearance', () => {
  it('accepts a pattern seed and a small raster picture and rejects anything else', () => {
    const png = 'data:image/png;base64,iVBORw0KGgo='
    expect(appearanceSchema.safeParse({}).success).toBe(true)
    expect(appearanceSchema.safeParse({ seed: 'a1b2c3d4', image: png }).success).toBe(true)
    expect(appearanceSchema.safeParse({ seed: '' }).success).toBe(false)
    expect(
      appearanceSchema.safeParse({ image: 'data:image/svg+xml;base64,PHN2Zz4=' }).success,
    ).toBe(false)
    expect(appearanceSchema.safeParse({ image: 'https://example.com/me.png' }).success).toBe(false)
    expect(appearanceSchema.safeParse({ image: png + 'A'.repeat(256 * 1024) }).success).toBe(false)
  })
  it('gives new accounts a colour no other account uses yet', () => {
    expect(nextAccountColor([])).toBe(accountColors[1])
    expect(nextAccountColor([accountColors[1], accountColors[2].toUpperCase()])).toBe(
      accountColors[3],
    )
  })
})

describe('signatures', () => {
  const identity = { accountId: 'a', id: 'i' }
  const key = identityKey('a', 'i')

  it('prefers the signature written in inlark, in the format it was written in', () => {
    const server = { ...identity, textSignature: 'Server', htmlSignature: '<b>Server</b>' }
    expect(identitySignature({ signatures: { [key]: 'Paul' } }, server)).toEqual({
      format: 'text',
      value: 'Paul',
    })
    expect(
      identitySignature(
        { signatures: { [key]: '<b>Paul</b>' }, htmlSignatures: { [key]: true } },
        server,
      ),
    ).toEqual({ format: 'html', value: '<b>Paul</b>' })
    // Clearing a signature is a choice, not a reason to fall back to the server's.
    expect(identitySignature({ signatures: { [key]: '' } }, server).value).toBe('')
  })

  it('falls back to the server identity, preferring its HTML signature', () => {
    expect(identitySignature(defaultSettings, { ...identity, htmlSignature: '<i>Hi</i>' })).toEqual(
      { format: 'html', value: '<i>Hi</i>' },
    )
    expect(
      identitySignature(defaultSettings, { ...identity, textSignature: 'Hi', htmlSignature: ' ' }),
    ).toEqual({ format: 'text', value: 'Hi' })
    expect(identitySignature(defaultSettings, identity)).toEqual({ format: 'text', value: '' })
  })

  it('accepts settings saved before the system title bar preference existed', () => {
    const { systemTitleBar: _, ...legacySettings } = defaultSettings
    expect(settingsSchema.parse(legacySettings)).toEqual(legacySettings)
    expect(settingsSchema.parse(legacySettings).systemTitleBar).toBeUndefined()
  })

  it('accepts settings saved before HTML signatures existed', () => {
    expect(settingsSchema.parse({ ...defaultSettings, signatures: { [key]: 'Paul' } })).toEqual({
      ...defaultSettings,
      signatures: { [key]: 'Paul' },
    })
  })
})
