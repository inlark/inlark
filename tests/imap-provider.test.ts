import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { mkdtemp, rm } from 'node:fs/promises'
import type { AddressInfo, Socket } from 'node:net'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createServer as createTlsServer } from 'node:tls'
import {
  isDraft,
  ProviderError,
  unlinkedServerDrafts,
  type Account,
  type ImapConnectionConfig,
} from '../packages/core/src'
import { ImapProvider, limitsFor, imapFlowOptions, ImapFlowPort } from '../packages/imap/src'
import { openInProcessIndex } from '../apps/desktop/src/main/imap-index/sqlite-index'
import { FakeImapServer } from './support/fake-imap'
import { detectAuth } from '../apps/desktop/src/main/auth-detection'

const config: ImapConnectionConfig = {
  protocol: 'imap',
  email: 'me@example.com',
  incoming: { host: 'imap.example.com', port: 993, security: 'tls', username: 'me' },
  outgoing: { host: 'smtp.example.com', port: 465, security: 'tls', username: 'me' },
  outgoingSameCredentials: true,
}
const me = { name: 'Me', email: 'me@example.com' }
const alex = { name: 'Alex', email: 'alex@example.org' }
let directory: string
let server: FakeImapServer
let providers: ImapProvider[] = []
let account: Account

function provider(options: Partial<ConstructorParameters<typeof ImapProvider>[0]> = {}) {
  const p = new ImapProvider({
    connectionId: 'c1',
    name: 'Work',
    config,
    password: 'disposable',
    index: openInProcessIndex(join(directory, 'index-' + providers.length + '.sqlite')),
    readAttachment: async () => new TextEncoder().encode('attached'),
    background: false,
    ports: server.port,
    timing: { sentCopyGraceMs: 0, initialBatch: 5, historicalBatch: 5, previews: 0 },
    ...options,
  })
  providers.push(p)
  return p
}
async function connected(options: Parameters<typeof provider>[0] = {}) {
  const p = provider(options)
  ;[account] = await p.connect()
  return p
}
/** Runs the provider's background synchronization once, as the loop would. */
const sync = (p: ImapProvider) => (p as any).syncPass('all') as Promise<void>
const historical = async (p: ImapProvider) => {
  while (await (p as any).historicalBatch());
}
const at = (minute: number) => new Date(Date.UTC(2026, 8, 20, 10, minute)).toISOString()

beforeEach(async () => {
  directory = await mkdtemp(join(tmpdir(), 'inlark-imap-'))
  server = new FakeImapServer()
  providers = []
})
afterEach(async () => {
  for (const p of providers) await p.close()
  await rm(directory, { recursive: true, force: true })
})

describe('IMAP connection and folders', () => {
  it('uses server-declared special folders and marks name guesses for review', async () => {
    server.boxes.delete('Archive')
    server.addMailbox('Archives', null, '\\Archive')
    const p = await connected()
    const review = await p.folderMappings()
    expect(review.mappings.sent).toEqual({ path: 'Sent', source: 'server' })
    expect(review.mappings.archive).toEqual({ path: 'Archives', source: 'name' })
    const boxes = await p.mailboxes(account)
    expect(boxes.find((b) => b.name === 'Inbox')?.role).toBe('inbox')
    expect(boxes.find((b) => b.name === 'Sent')?.role).toBe('sent')
  })
  it('lets the user choose or create a missing folder, and that choice wins', async () => {
    server.boxes.delete('Archive')
    const p = await connected()
    expect((await p.folderMappings()).mappings.archive).toBeUndefined()
    const review = await p.setFolderMappings(account, {
      archive: { path: 'Old mail', create: true },
      junk: null,
    })
    expect(server.boxes.has('Old mail')).toBe(true)
    expect(review.mappings.archive).toEqual({ path: 'Old mail', source: 'user' })
    expect(review.mappings.junk).toBeNull()
    expect((await p.mailboxes(account)).find((b) => b.name === 'Junk')?.role).toBeNull()
  })
  it('creates a missing folder where the server keeps its folders', async () => {
    for (const path of ['Sent', 'Drafts', 'Trash', 'Archive', 'Junk']) server.boxes.delete(path)
    server.addMailbox('INBOX/Sent', '\\Sent')
    const p = await connected()
    const review = await p.setFolderMappings(account, {
      archive: { path: 'Archive', create: true },
    })
    expect(review.mappings.archive).toEqual({ path: 'INBOX/Archive', source: 'user' })
    expect(server.boxes.has('INBOX/Archive')).toBe(true)
    expect(server.boxes.has('Archive')).toBe(false)
  })
  it('reports incoming authentication failures without trying anything else', async () => {
    const p = provider({ password: 'wrong' })
    await expect(p.connect()).rejects.toMatchObject({ code: 'authentication' })
    expect(server.commands).toEqual([])
  })
  it('explains and disables unsafe actions when capabilities are missing', () => {
    expect(limitsFor(new Set(['MOVE', 'UIDPLUS']))).toEqual({})
    expect(limitsFor(new Set(['MOVE'])).destroy).toContain('UIDPLUS')
    expect(limitsFor(new Set(['MOVE'])).move).toBeUndefined()
    expect(limitsFor(new Set([])).move).toContain('MOVE nor UIDPLUS')
  })
})

describe('IMAP TLS policy', () => {
  it('preserves the account-wide email ID returned by ImapFlow', async () => {
    const port = new ImapFlowPort({ ...config.incoming, password: 'x' }, 'command')
    vi.spyOn((port as any).client, 'fetch').mockImplementation(async function* () {
      yield { uid: 17, emailId: '18446744073709551615' }
    })
    expect(await port.fetch('17', { envelope: true })).toEqual([
      expect.objectContaining({ uid: 17, emailId: '18446744073709551615' }),
    ])
  })
  it('verifies certificates and never falls back to plaintext', () => {
    const tls = imapFlowOptions({ ...config.incoming, password: 'x' }, 'command')
    expect(tls).toMatchObject({
      secure: true,
      tls: { rejectUnauthorized: true, minVersion: 'TLSv1.2' },
    })
    const starttls = imapFlowOptions(
      { ...config.incoming, port: 143, security: 'starttls', password: 'x' },
      'idle',
    )
    expect(starttls).toMatchObject({
      secure: false,
      doSTARTTLS: true,
      tls: { rejectUnauthorized: true },
    })
    expect(starttls.servername).toBe('imap.example.com')
    expect(
      imapFlowOptions({ ...config.incoming, host: '127.0.0.1', password: 'x' }, 'command')
        .servername,
    ).toBeUndefined()
  })
  it('refuses a mailbox-wide EXPUNGE and a MOVE emulation in the adapter itself', async () => {
    const port = new ImapFlowPort({ ...config.incoming, password: 'x' }, 'command')
    ;(port as any).client.capabilities = new Map([['IMAP4rev1', true]])
    const expunge = vi.spyOn((port as any).client, 'messageDelete')
    const move = vi.spyOn((port as any).client, 'messageMove')
    expect(() => port.expunge([1])).toThrow(ProviderError)
    expect(() => port.move([1], 'Archive')).toThrow(ProviderError)
    expect(expunge).not.toHaveBeenCalled()
    expect(move).not.toHaveBeenCalled()
  })
  it('never mistakes a failed STATUS or a missing message for an empty result', async () => {
    const port = new ImapFlowPort({ ...config.incoming, password: 'x' }, 'command')
    const client = (port as any).client
    // ImapFlow answers a failed STATUS with false and a missing message with no content.
    vi.spyOn(client, 'status').mockResolvedValue(false)
    vi.spyOn(client, 'download').mockResolvedValue({})
    vi.spyOn(client, 'fetch').mockImplementation(async function* () {
      yield { uid: 3, size: 10 }
    })
    await expect(port.status('Projects')).rejects.toMatchObject({ code: 'command' })
    await expect(port.download(3, '1', 100)).rejects.toMatchObject({ code: 'notFound' })
    expect(await port.source(3, 100)).toBeUndefined()
  })
  it('requires an explicit message count before reporting an empty folder', async () => {
    const port = new ImapFlowPort({ ...config.incoming, password: 'x' }, 'command')
    vi.spyOn((port as any).client, 'status')
      .mockResolvedValueOnce({ path: 'Projects', unseen: 0 })
      .mockResolvedValueOnce({ path: 'Projects', messages: 0, unseen: 0 })
    await expect(port.status('Projects')).rejects.toMatchObject({ code: 'command' })
    expect(await port.status('Projects')).toMatchObject({ messages: 0 })
  })
  it('distinguishes a refused UID search from a successful empty result', async () => {
    const port = new ImapFlowPort({ ...config.incoming, password: 'x' }, 'command')
    vi.spyOn((port as any).client, 'search')
      .mockResolvedValueOnce(false)
      .mockResolvedValueOnce([])
    await expect(port.search({ all: true })).rejects.toMatchObject({ code: 'command' })
    expect(await port.search({ all: true })).toEqual([])
  })
  it('saves a named text part in its original charset while still decoding the transfer encoding', async () => {
    const port = new ImapFlowPort({ ...config.incoming, password: 'x' }, 'command')
    const client = (port as any).client
    client.mailbox = { path: 'INBOX' }
    const original = Buffer.from('Grüße', 'latin1')
    const headers =
      'Content-Type: text/plain; charset=iso-8859-1; name=notes.txt\r\n' +
      'Content-Transfer-Encoding: base64\r\n\r\n'
    vi.spyOn(client, 'fetchOne').mockResolvedValue({
      uid: 3,
      bodyParts: new Map([
        ['2.mime', Buffer.from(headers)],
        ['2', Buffer.from(original.toString('base64'))],
      ]),
    })
    expect(await port.download(3, '2', 100)).toEqual(new Uint8Array(original))
    expect(new TextDecoder().decode((await port.text(3, '2', 100)).content)).toBe('Grüße')
  })
})

describe('ImapFlow adapter on the wire', () => {
  const fixture = (name: string) => readFileSync(new URL('./fixtures/tls/' + name, import.meta.url))
  // RFC 7162 section 3.1.3: store modifiers, when present, sit between the UIDs and the flags.
  const validStore = /^UID STORE \S+ (\(UNCHANGEDSINCE \d+\) )?[+-]FLAGS(\.SILENT)? \([^()]*\)$/i
  /**
   * Just enough IMAP to select a folder and store flags. Strict where lenient servers are not: a
   * malformed STORE is answered with BAD instead of having its modifier ignored. Records each STORE.
   */
  async function strictServer() {
    const stores: string[] = []
    const sockets = new Set<Socket>()
    const server = createTlsServer(
      { key: fixture('server.key'), cert: fixture('server.crt') },
      (socket) => {
        sockets.add(socket)
        socket.on('error', () => socket.destroy())
        socket.write('* OK [CAPABILITY IMAP4rev1 ENABLE CONDSTORE] Ready\r\n')
        let buffer = ''
        socket.on('data', (chunk: Buffer) => {
          buffer += chunk.toString('latin1')
          for (let end = buffer.indexOf('\r\n'); end >= 0; end = buffer.indexOf('\r\n')) {
            const [tag, ...words] = buffer.slice(0, end).split(' ')
            buffer = buffer.slice(end + 2)
            const command = words.join(' ')
            const name = words.slice(0, words[0]?.toUpperCase() === 'UID' ? 2 : 1).join(' ')
            const reply = (...lines: string[]) =>
              socket.write([...lines, tag + ' OK Done'].map((line) => line + '\r\n').join(''))
            switch (name.toUpperCase()) {
              case 'CAPABILITY':
                reply('* CAPABILITY IMAP4rev1 ENABLE CONDSTORE')
                break
              case 'ENABLE':
                reply('* ENABLED CONDSTORE')
                break
              case 'SELECT':
                reply(
                  '* 1 EXISTS',
                  '* FLAGS (\\Seen \\Flagged)',
                  '* OK [PERMANENTFLAGS (\\Seen \\Flagged \\*)] Flags permitted',
                  '* OK [UIDVALIDITY 1] UIDs valid',
                  '* OK [UIDNEXT 8] Predicted next UID',
                  '* OK [HIGHESTMODSEQ 42] Highest',
                )
                break
              case 'UID STORE':
                stores.push(command)
                if (validStore.test(command)) reply()
                else socket.write(tag + ' BAD Could not parse command\r\n')
                break
              default:
                reply()
                if (name.toUpperCase() === 'LOGOUT') socket.end()
            }
          }
        })
      },
    )
    server.on('tlsClientError', () => undefined)
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
    const close = async () => {
      sockets.forEach((s) => s.destroy())
      await new Promise<void>((resolve) => server.close(() => resolve()))
    }
    return { port: (server.address() as AddressInfo).port, stores, close }
  }

  it('sends a conditional STORE a strict server accepts', async () => {
    const { port, stores, close } = await strictServer()
    const imap = new ImapFlowPort(
      {
        ...config.incoming,
        host: '127.0.0.1',
        port,
        password: 'x',
        timeoutMs: 3000,
        tls: { ca: fixture('ca.crt') },
      },
      'command',
    )
    try {
      await imap.connect()
      expect(imap.condstore).toBe(true)
      await imap.select('INBOX')
      expect(await imap.store([7], 'add', ['\\Seen'], '42')).toBe(true)
      expect(stores).toEqual(['UID STORE 7 (UNCHANGEDSINCE 42) +FLAGS (\\Seen)'])
    } finally {
      await imap.close()
      await close()
    }
  })
})

describe('IMAP indexing and reading', () => {
  it('shows and counts Gmail emails once across Inbox, All Mail and labels', async () => {
    server.capabilities.add('X-GM-EXT-1')
    server.addMailbox('[Gmail]/All Mail', '\\All')
    server.addMailbox('Personal')
    const input = {
      emailId: '18446744073709551615',
      messageId: 'root@x',
      subject: 'Plans',
      from: [alex],
      date: at(1),
      text: 'Shall we?',
      attachments: [{ name: 'plans.txt', type: 'text/plain', content: 'Plan A' }],
    }
    for (const path of ['INBOX', '[Gmail]/All Mail', 'Personal']) server.deliver(path, input)
    const reply = {
      emailId: '18446744073709551614',
      messageId: 'reply@x',
      references: ['root@x'],
      subject: 'Re: Plans',
      date: at(2),
      text: 'Yes.',
    }
    for (const path of ['Sent', '[Gmail]/All Mail']) server.deliver(path, reply)
    const p = await connected()
    await sync(p)
    for (const query of [{ view: 'inbox' }, { view: 'all' }, { view: 'all', text: 'Plans' }]) {
      const page = await p.query(account, query)
      expect(page.total).toBe(1)
      expect(page.items[0].count).toBe(2)
    }
    const [thread] = (await p.query(account, { view: 'inbox' })).items
    const messages = await p.conversation(account, thread.id)
    expect(messages.map((m) => m.text?.trim())).toEqual(['Shall we?', 'Yes.'])
    // The list summary opens the reader before bodies load, so it shows the same emails.
    expect(thread.messages.map((m) => m.id).sort()).toEqual(messages.map((m) => m.id).sort())
    expect(new TextDecoder().decode(await p.download(account, messages[0].attachments![0]))).toBe(
      'Plan A',
    )
    // Actions still receive all five verified mailbox + UID locations.
    const locations = await p.conversationMetadata(account, [thread.id])
    expect(locations).toHaveLength(5)
    const updated = await p.update(
      account,
      Object.fromEntries(locations.map((m) => [m.id, { keywords: { $seen: true } }])),
    )
    expect(updated.failures).toEqual([])
    expect(updated.updated).toHaveLength(5)
  })
  it('deduplicates by server identity when Message-ID is absent and preserves distinct emails', async () => {
    const same = { emailId: '123', subject: 'No header ID', date: at(1), text: 'One email' }
    server.deliver('INBOX', same)
    server.deliver('Archive', same)
    // Reused Message-ID headers are not proof that two emails are identical.
    server.deliver('INBOX', { emailId: '124', messageId: 'shared@x', date: at(2), text: 'First' })
    server.deliver('Archive', {
      emailId: '125',
      messageId: 'shared@x',
      date: at(3),
      text: 'Second',
    })
    server.deliver('INBOX', { messageId: 'plain@x', date: at(4), text: 'Plain first' })
    server.deliver('Archive', { messageId: 'plain@x', date: at(5), text: 'Plain second' })
    const p = await connected()
    await sync(p)
    const page = await p.query(account, { view: 'all' })
    expect(page.total).toBe(3)
    const noHeader = page.items.find((c) => c.subject === same.subject)!
    expect(noHeader.count).toBe(1)
    expect(await p.conversation(account, noHeader.id)).toHaveLength(1)
    for (const thread of page.items.filter((c) => c.id !== noHeader.id)) {
      expect(thread.count).toBe(2)
      expect(await p.conversation(account, thread.id)).toHaveLength(2)
    }
  })
  it('reads another location if the first Gmail location disappeared or became stale', async () => {
    const input = { emailId: '123', messageId: 'same@x', date: at(1), text: 'Still here' }
    const inboxUid = server.deliver('INBOX', input)
    server.deliver('Archive', input)
    const p = await connected()
    await sync(p)
    const [thread] = (await p.query(account, { view: 'inbox' })).items
    server.remove('INBOX', inboxUid)
    expect((await p.conversation(account, thread.id)).map((m) => m.text?.trim())).toEqual([
      'Still here',
    ])
    server.deliver('INBOX', input)
    await sync(p)
    server.resetUidValidity('INBOX')
    expect((await p.conversation(account, thread.id)).map((m) => m.text?.trim())).toEqual([
      'Still here',
    ])
  })
  it('bounds an empty preview on opening while preserving the full HTML body', async () => {
    const html = ' '.repeat(4096) + '<p>Full message content</p>'
    server.deliver('INBOX', { messageId: 'html@x', subject: 'HTML', date: at(1), html })
    const p = await connected()
    // Exercise the large-message, per-part path without allocating a large attachment.
    const port = server.commandPorts[0]
    const fetch = port.fetch.bind(port)
    vi.spyOn(port, 'fetch').mockImplementation(async (...args) =>
      (await fetch(...args)).map((m) => ({
        ...m,
        ...(args[1].size ? { size: 10_000_001 } : {}),
      })),
    )
    await sync(p)
    const [thread] = (await p.query(account, { view: 'inbox' })).items
    expect(thread.messages[0].preview).toBe('')

    const [message] = await p.conversation(account, thread.id)
    expect(message.text).toBe('')
    expect(message.html).toBe(html)
    expect(message.preview).toBe('')

    const [reopened] = await p.messages(account, [message.id], true)
    expect(reopened.html).toBe(message.html)
    expect(reopened.preview).toBe('')
  })
  it('indexes recent Inbox mail first and reports incomplete results until history is indexed', async () => {
    for (let i = 0; i < 12; i++)
      server.deliver('INBOX', {
        messageId: 'm' + i + '@x',
        subject: 'Message ' + i,
        from: [alex],
        date: at(i),
      })
    const p = await connected()
    const events: any[] = []
    p.subscribe((e) => events.push(e))
    await sync(p)
    let page = await p.query(account, { view: 'inbox' })
    expect(page.items.map((c) => c.subject)).toEqual([
      'Message 11',
      'Message 10',
      'Message 9',
      'Message 8',
      'Message 7',
    ])
    expect(page.incomplete).toBe(true)
    expect(events.find((e) => e.type === 'indexing').indexing).toMatchObject({
      indexed: 5,
      total: 12,
      complete: false,
    })
    await historical(p)
    // Historical indexing never looks like new mail.
    expect(events.filter((e) => e.type === 'changed' && !e.historical)).toHaveLength(1)
    expect(events.filter((e) => e.type === 'changed' && e.historical).length).toBeGreaterThan(0)
    page = await p.query(account, { view: 'inbox' })
    expect(page.total).toBe(12)
    expect(page.incomplete).toBeUndefined()
    expect(events.at(-1).indexing).toMatchObject({ indexed: 12, total: 12, complete: true })
  })
  it('paginates without duplicates while older mail is still being indexed', async () => {
    for (let i = 0; i < 12; i++)
      server.deliver('INBOX', { messageId: 'm' + i + '@x', subject: 'M' + i, date: at(i) })
    const p = await connected()
    await sync(p)
    const first = await p.query(account, { view: 'inbox' }, 0, 3)
    await historical(p)
    const second = await p.query(account, { view: 'inbox' }, first.next!, 3)
    const seen = [...first.items, ...second.items].map((c) => c.subject)
    expect(new Set(seen).size).toBe(6)
    expect(seen).toEqual(['M11', 'M10', 'M9', 'M8', 'M7', 'M6'])
  })
  it('retains only pending historical UIDs, including a failed batch that must be retried', async () => {
    for (let i = 0; i < 13; i++) server.deliver('INBOX', { subject: 'Mail ' + i })
    const p = await connected({
      timing: { initialBatch: 5, historicalBatch: 5, previews: 0, fullReconcileMs: -1 },
    })
    await sync(p)
    await (p as any).historicalBatch()
    const pending = (p as any).uidLists as Map<string, number[]>
    expect([...pending.values()]).toEqual([[1, 2, 3]])
    server.hooks.set('FETCH:before', () => {
      throw new ProviderError('network', 'Interrupted')
    })
    await expect((p as any).historicalBatch()).rejects.toThrow('Interrupted')
    await historical(p)
    await sync(p)
    expect((await p.query(account, { view: 'inbox' })).total).toBe(13)
    expect(pending.size).toBe(0)
  })
  it('groups a conversation across folders by Message-ID and References, never by subject alone', async () => {
    server.deliver('INBOX', {
      messageId: 'root@x',
      subject: 'Plans',
      from: [alex],
      date: at(1),
      text: 'Shall we?',
    })
    server.deliver('Sent', {
      messageId: 'reply@x',
      inReplyTo: 'root@x',
      references: ['root@x'],
      subject: 'Re: Plans',
      from: [me],
      date: at(2),
      text: 'Yes.',
    })
    server.deliver('INBOX', { messageId: 'other@x', subject: 'Plans', from: [alex], date: at(3) })
    const p = await connected()
    await sync(p)
    const page = await p.query(account, { view: 'all' })
    const plans = page.items.find((c) => c.count === 2)!
    expect(plans.messages.map((m) => m.subject).sort()).toEqual(['Plans', 'Re: Plans'])
    expect(page.items).toHaveLength(2)
    const messages = await p.conversation(account, plans.id)
    expect(messages.map((m) => m.text?.trim())).toEqual(['Shall we?', 'Yes.'])
  })
  it('joins a reply indexed before its ancestor and keeps the old conversation ID working', async () => {
    const p = await connected()
    server.deliver('INBOX', {
      messageId: 'b@x',
      references: ['a@x'],
      inReplyTo: 'a@x',
      subject: 'Re: A',
      date: at(2),
    })
    server.deliver('INBOX', {
      messageId: 'c@x',
      references: ['z@x'],
      subject: 'Re: A',
      date: at(3),
    })
    await sync(p)
    const before = (await p.query(account, { view: 'inbox' })).items
    expect(before).toHaveLength(2)
    // The shared ancestor arrives (e.g. from a folder indexed later) and references both lines.
    server.deliver('Archive', { messageId: 'a@x', references: ['z@x'], subject: 'A', date: at(1) })
    await sync(p)
    const after = (await p.query(account, { view: 'all' })).items
    expect(after).toHaveLength(1)
    for (const old of before) expect((await p.conversation(account, old.id)).length).toBe(3)
  })
  it('discards stale locations after a UIDVALIDITY change and reindexes', async () => {
    server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
    const p = await connected()
    await sync(p)
    const [before] = (await p.query(account, { view: 'inbox' })).items
    server.resetUidValidity('INBOX')
    server.deliver('INBOX', { messageId: 'b@x', subject: 'B', date: at(2) })
    await sync(p)
    const after = await p.query(account, { view: 'inbox' })
    expect(after.items.map((c) => c.subject)).toEqual(['B', 'A'])
    expect(after.items.find((c) => c.subject === 'A')!.messages[0].id).not.toBe(
      before.messages[0].id,
    )
    expect(await p.messages(account, [before.messages[0].id])).toEqual([])
  })
  it('recovers when the server rebuilds a folder after a search but before its first sync', async () => {
    const uid = server.deliver('INBOX', { subject: 'Old' })
    const p = await connected()
    expect((await p.query(account, { view: 'inbox', subject: 'Old' })).total).toBe(1)
    server.remove('INBOX', uid)
    server.resetUidValidity('INBOX')
    server.deliver('INBOX', { subject: 'New' })
    await sync(p)
    expect((await p.query(account, { view: 'inbox' })).items.map((c) => c.subject)).toEqual(['New'])
  })
  it('stops historical indexing and requests a fresh sync when UIDs change mid-backfill', async () => {
    for (let i = 0; i < 6; i++) server.deliver('INBOX', { subject: 'Mail ' + i })
    const p = await connected()
    await sync(p)
    const port = server.commandPorts[0]
    const stale = await port.status('INBOX')
    server.resetUidValidity('INBOX')
    const request = vi.spyOn(p, 'requestSync')
    const changed = vi.fn()
    p.subscribe((e) => e.type === 'changed' && e.historical && changed())
    expect(await (p as any).historicalBatch()).toBe(false)
    expect(request).toHaveBeenCalledWith('all')
    expect(changed).not.toHaveBeenCalled()
    // STATUS can lag behind SELECT. The next sync must select again regardless of the counts.
    vi.spyOn(port, 'status').mockResolvedValueOnce(stale)
    await sync(p)
    await historical(p)
    expect((await p.query(account, { view: 'inbox' })).total).toBe(6)
  })
  it('notices messages expunged by another client', async () => {
    const uid = server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
    server.deliver('INBOX', { messageId: 'b@x', subject: 'B', date: at(2) })
    const p = await connected()
    await sync(p)
    server.remove('INBOX', uid)
    await sync(p)
    expect((await p.query(account, { view: 'inbox' })).items.map((c) => c.subject)).toEqual(['B'])
  })
  it('falls back to comparing flags when the server lacks CONDSTORE', async () => {
    server.capabilities.delete('CONDSTORE')
    const uid = server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
    const p = await connected()
    await sync(p)
    expect((await p.query(account, { view: 'inbox' })).items[0].unread).toBe(true)
    server.setFlags('INBOX', uid, ['\\Seen'])
    await sync(p)
    expect((await p.query(account, { view: 'inbox' })).items[0].unread).toBe(false)
  })
  it('compares flags in a mailbox without modseqs even on a CONDSTORE connection', async () => {
    const uid = server.deliver('INBOX', { subject: 'Test' })
    const p = await connected()
    const port = server.commandPorts[0]
    const select = port.select.bind(port)
    vi.spyOn(port, 'select').mockImplementation(async (path) => ({
      ...(await select(path)),
      highestModseq: undefined,
    }))
    await sync(p)
    server.setFlags('INBOX', uid, ['\\Seen', '\\Flagged'])
    await sync(p)
    expect((await p.query(account, { view: 'inbox' })).items[0]).toMatchObject({
      unread: false,
      starred: true,
    })
  })
  describe('read and starred state on a server without CONDSTORE', () => {
    // Every flag is compared for the newest three messages only, or six on a full comparison.
    const timing = {
      sentCopyGraceMs: 0,
      initialBatch: 5,
      historicalBatch: 5,
      previews: 0,
      recentFlags: 3,
      recentFlagsFull: 6,
    }
    const flagsOf = async (p: ImapProvider, uid: number) => {
      const { index, accountId } = p as any
      const inbox = (await index.listMailboxes(accountId)).find((b: any) => b.path === 'INBOX')
      return (await index.messagesAt(accountId, inbox.id, [uid]))[0].flags as string[]
    }
    /** The searches about state, leaving out the ones that list a folder to find expunges. */
    const asked = () => server.searches.filter((criteria) => !criteria.all)
    let uids: number[]
    beforeEach(() => {
      server.capabilities.delete('CONDSTORE')
      uids = Array.from({ length: 12 }, (_, i) =>
        server.deliver('INBOX', {
          messageId: 'old' + i + '@x',
          subject: 'Old ' + i,
          date: at(i),
          flags: i === 1 ? ['\\Answered'] : [],
        }),
      )
    })

    it('follows mail read elsewhere however old it is', async () => {
      const p = await connected({ timing })
      await sync(p)
      await historical(p)
      // Older than anything compared flag by flag, and read on another device.
      server.setFlags('INBOX', uids[0], ['\\Seen'])
      server.setFlags('INBOX', uids[1], ['\\Answered', '\\Seen'])
      await sync(p)
      expect(await flagsOf(p, uids[0])).toEqual(['\\Seen'])
      // The flag inlark already knew stays; only the read state was learned.
      expect(await flagsOf(p, uids[1])).toEqual(['\\Answered', '\\Seen'])
      expect(
        (await p.query(account, { view: 'inbox' })).items.filter((c) => c.unread),
      ).toHaveLength(10)
      // And marked unread again elsewhere.
      server.setFlags('INBOX', uids[0], [])
      await sync(p)
      expect(await flagsOf(p, uids[0])).toEqual([])
    })

    it('follows a star set elsewhere on old mail at the next full comparison', async () => {
      const p = await connected({ timing: { ...timing, fullReconcileMs: -1 } })
      await sync(p)
      await historical(p)
      server.setFlags('INBOX', uids[0], ['\\Flagged'])
      server.setFlags('INBOX', uids[11], ['\\Flagged'])
      await sync(p)
      expect(await flagsOf(p, uids[0])).toEqual(['\\Flagged'])
      expect(await flagsOf(p, uids[11])).toEqual(['\\Flagged'])
      server.setFlags('INBOX', uids[0], [])
      await sync(p)
      expect(await flagsOf(p, uids[0])).toEqual([])
      expect(await flagsOf(p, uids[11])).toEqual(['\\Flagged'])
    })

    it('does not count an expunge check as a full flag comparison', async () => {
      vi.useFakeTimers()
      try {
        server.setFlags('INBOX', uids[11], ['\\Seen'])
        const p = await connected({ timing: { ...timing, fullReconcileMs: 1000 } })
        await sync(p)
        await historical(p)
        server.setFlags('INBOX', uids[0], ['\\Flagged'])
        await vi.advanceTimersByTimeAsync(600)
        server.remove('INBOX', uids[11])
        await sync(p)
        await vi.advanceTimersByTimeAsync(500)
        await sync(p)
        expect(await flagsOf(p, uids[0])).toEqual(['\\Flagged'])
      } finally {
        vi.useRealTimers()
      }
    })

    it('follows a star in the Inbox as soon as the server announces it', async () => {
      const p = await connected({
        background: true,
        timing: { ...timing, reconcileMs: 60_000 },
      })
      await vi.waitFor(() =>
        expect(server.ports.some((port) => port.purpose === 'idle')).toBe(true),
      )
      await vi.waitFor(async () => expect(await flagsOf(p, uids[0])).toEqual([]))
      // No count changes, and the periodic full comparison is a quarter of an hour away.
      server.setFlags('INBOX', uids[0], ['\\Flagged'])
      await vi.waitFor(async () => expect(await flagsOf(p, uids[0])).toEqual(['\\Flagged']))
    })

    it('still acts on an announcement after the pass it arrived for failed', async () => {
      const p = await connected({
        background: true,
        timing: { ...timing, reconcileMs: 60_000 },
      })
      await vi.waitFor(() =>
        expect(server.ports.some((port) => port.purpose === 'idle')).toBe(true),
      )
      await vi.waitFor(async () => expect(await flagsOf(p, uids[0])).toEqual([]))
      // The pass the announcement asks for loses its connection while asking for the lists.
      server.hooks.set('SEARCH:before', () => {
        throw new ProviderError('network', 'Connection closed.')
      })
      server.setFlags('INBOX', uids[0], ['\\Flagged'])
      // Nothing about the counts says to look again, only the announcement that was kept.
      await vi.waitFor(async () => expect(await flagsOf(p, uids[0])).toEqual(['\\Flagged']), {
        timeout: 8000,
        interval: 100,
      })
      expect(server.hooks.has('SEARCH:before')).toBe(false)
    })

    it('asks for the list of unread mail only when its own count is off', async () => {
      const p = await connected({ timing })
      await sync(p)
      await historical(p)
      // New mail changes the unread count, and comparing the newest messages already explains it.
      server.deliver('INBOX', { messageId: 'new@x', subject: 'New', date: at(20) })
      server.searches.length = 0
      await sync(p)
      expect(asked()).toEqual([{ flagged: true }])
      // Read on another device, beyond the newest messages: the counts disagree, so it asks.
      server.setFlags('INBOX', uids[0], ['\\Seen'])
      server.searches.length = 0
      await sync(p)
      expect(asked()).toEqual([{ seen: false }, { flagged: true }])
    })
  })
  it('searches on the server across folders and indexes matches it had not seen yet', async () => {
    for (let i = 0; i < 8; i++)
      server.deliver('Archive', { messageId: 'a' + i + '@x', subject: 'Old ' + i, date: at(i) })
    server.deliver('Archive', {
      messageId: 'needle@x',
      subject: 'Invoice',
      date: at(0),
      text: 'Needle inside',
      attachments: [{ name: 'invoice.pdf', type: 'application/pdf', content: 'pdf' }],
    })
    server.deliver('Junk', { messageId: 'spam@x', subject: 'Needle spam', date: at(9) })
    const p = await connected()
    await sync(p)
    const found = await p.query(account, { view: 'all', text: 'needle' })
    expect(found.items.map((c) => c.subject)).toEqual(['Invoice'])
    expect(found.items[0].hasAttachment).toBe(true)
    expect(
      (await p.query(account, { view: 'all', text: 'needle', hasAttachment: true })).items,
    ).toHaveLength(1)
    const [message] = await p.conversation(account, found.items[0].id)
    expect(message.attachments).toMatchObject([{ name: 'invoice.pdf', type: 'application/pdf' }])
    const bytes = await p.download(account, message.attachments![0])
    expect(new TextDecoder().decode(bytes)).toBe('pdf')
  })
  it('includes new matches in a repeated search as soon as the folder syncs', async () => {
    const p = await connected()
    await sync(p)
    const query = { view: 'inbox', subject: 'Invoice' } as const
    expect((await p.query(account, query)).total).toBe(0)
    server.deliver('INBOX', { subject: 'Invoice' })
    await sync(p)
    expect((await p.query(account, query)).total).toBe(1)
  })
  it('closes the IDLE connection if the account disconnects during SELECT', async () => {
    const p = await connected()
    server.hooks.set('SELECT:before', () => p.dispose())
    const idle = (p as any).idleLoop()
    const closed = vi.fn()
    server.ports.at(-1)!.on('close', closed)
    await idle
    expect(closed).toHaveBeenCalledOnce()
  })
  it('picks up new Inbox mail announced on the IDLE connection', async () => {
    const p = await connected({
      background: true,
      timing: { reconcileMs: 60_000, sentCopyGraceMs: 0, previews: 0 },
    })
    const changed = vi.fn()
    p.subscribe((e) => e.type === 'changed' && !e.historical && changed())
    await vi.waitFor(() => expect(server.ports.some((port) => port.purpose === 'idle')).toBe(true))
    await vi.waitFor(() => expect(server.commands).toContain('SEARCH'))
    server.deliver('INBOX', { messageId: 'new@x', subject: 'Fresh', date: at(5) })
    await vi.waitFor(async () =>
      expect((await p.query(account, { view: 'inbox' })).items.map((c) => c.subject)).toEqual([
        'Fresh',
      ]),
    )
    expect(changed).toHaveBeenCalled()
  })
  it('keeps refreshing other folders while new Inbox mail keeps arriving', async () => {
    vi.useFakeTimers()
    try {
      const p = await connected({ background: true, timing: { reconcileMs: 1000, previews: 0 } })
      await vi.advanceTimersByTimeAsync(0)
      server.deliver('Archive', { subject: 'Filed elsewhere' })
      for (let i = 0; i < 3; i++) {
        await vi.advanceTimersByTimeAsync(300)
        server.deliver('INBOX', { subject: 'New ' + i })
      }
      await vi.advanceTimersByTimeAsync(100)
      expect((await p.query(account, { view: 'archive' })).total).toBe(1)
    } finally {
      vi.useRealTimers()
    }
  })
  it('reconnects the command connection after it drops', async () => {
    server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
    const p = await connected()
    await sync(p)
    server.commandPorts[0].drop()
    expect(
      (
        await p.conversationMetadata(account, [
          (await p.query(account, { view: 'inbox' })).items[0].id,
        ])
      ).length,
    ).toBe(1)
    expect(server.commandPorts).toHaveLength(2)
  })
})

describe('IMAP list codes and links', () => {
  const previews = { sentCopyGraceMs: 0, initialBatch: 5, historicalBatch: 5, previews: 5 }
  const rows = async (p: ImapProvider) => (await p.query(account, { view: 'inbox' })).items
  it('lets a reader open between batches of previews, then finishes the backlog', async () => {
    server.deliver('INBOX', { subject: 'Open me', text: 'Ready to read' })
    const p = await connected({ timing: previews })
    await sync(p)
    const [existing] = await rows(p)
    const port = server.commandPorts[0]
    const source = vi.spyOn(port, 'source')
    const text = port.text.bind(port)
    let opening!: ReturnType<typeof p.conversation>
    const preview = vi.spyOn(port, 'text').mockImplementationOnce(async (...args) => {
      opening = p.conversation(account, existing.id)
      // Let the reader queue its request while this body part is still arriving.
      await new Promise<void>((resolve) => setImmediate(resolve))
      return text(...args)
    })
    for (let i = 0; i < 15; i++) server.deliver('INBOX', { subject: 'Mail ' + i, text: 'New ' + i })
    await sync(p)
    await vi.waitFor(() => expect(preview).toHaveBeenCalledTimes(15))
    const [opened] = await opening
    expect(opened.text?.trim()).toBe('Ready to read')
    const before = preview.mock.invocationCallOrder.filter(
      (n) => n < source.mock.invocationCallOrder[0],
    )
    expect(before.length).toBeGreaterThan(0)
    expect(before.length).toBeLessThanOrEqual(5)
    await vi.waitFor(async () => expect((await rows(p)).every((c) => c.preview)).toBe(true))
  })
  it('does not download body parts when preview fetching is disabled', async () => {
    server.deliver('INBOX', { subject: 'Existing', text: 'Old mail' })
    const p = await connected({ timing: { previews: 0 } })
    const text = vi.spyOn(server.commandPorts[0], 'text')
    await sync(p)
    server.deliver('INBOX', { subject: 'Arrival', text: 'New mail' })
    await sync(p)
    expect(text).not.toHaveBeenCalled()
  })
  it('finds a code or link with the preview it downloads, and keeps it in the index', async () => {
    server.deliver('INBOX', {
      messageId: 'code@x',
      subject: 'Sign in to Example',
      date: at(2),
      text: 'Hi,\n\nYour verification code is 482913.\n\nIt expires in 10 minutes.',
    })
    server.deliver('INBOX', {
      messageId: 'link@x',
      subject: 'Your account',
      date: at(1),
      text: 'Click the link below to sign in:\n\nhttps://example.com/login?token=9f8e7d\n\nThanks',
    })
    const p = await connected({ detectAuth, timing: previews })
    await sync(p)
    await vi.waitFor(async () => expect((await rows(p)).every((c) => c.preview)).toBe(true))
    const [code, link] = await rows(p)
    expect(code.auth).toEqual({
      messageId: code.messages[0].id,
      candidate: { type: 'code', value: '482913' },
    })
    expect(link.auth?.candidate).toEqual({
      type: 'link',
      value: 'https://example.com/login?token=9f8e7d',
      action: 'signIn',
    })
    // Kept with the preview, so later lists never need the body again.
    const [stored] = await (p as any).index.messages(account.id, [code.messages[0].id])
    expect(stored.auth).toEqual({ type: 'code', value: '482913' })
  })
  it('falls back to the subject and preview of rows checked before', async () => {
    server.deliver('INBOX', {
      messageId: 'subject@x',
      subject: '482913 is your verification code',
      date: at(1),
      text: 'Enter it to finish signing in.',
    })
    server.deliver('INBOX', { messageId: 'plain@x', subject: 'Lunch?', date: at(0), text: 'Hi' })
    const p = await connected({ detectAuth })
    await sync(p)
    const [code, plain] = await rows(p)
    expect(code.auth?.candidate).toEqual({ type: 'code', value: '482913' })
    expect(plain.auth).toEqual({ messageId: plain.messages[0].id })
  })
  it('never offers a draft’s code, and lists nothing without a detector', async () => {
    server.deliver('Drafts', {
      messageId: 'draft@x',
      subject: 'Your verification code: 482913',
      date: at(1),
      text: 'Draft',
      flags: ['\\Draft'],
    })
    // Gmail files drafts without the Draft flag.
    server.deliver('Drafts', {
      messageId: 'gmail-draft@x',
      subject: 'Your verification code: 731904',
      date: at(2),
      text: 'Draft',
    })
    const p = await connected({ detectAuth })
    await sync(p)
    const drafts = (await p.query(account, { view: 'drafts' })).items
    expect(drafts).toHaveLength(2)
    for (const draft of drafts) expect(draft.auth).toEqual({ messageId: draft.messages[0].id })
    const [draft] = drafts
    const without = await connected()
    await sync(without)
    expect((await without.query(account, { view: 'drafts' })).items[0].auth).toBeUndefined()
  })
})

describe('IMAP text in legacy charsets', () => {
  const french = 'la référence est citée, le retourner dûment tamponné'
  const html =
    '<html><head><meta http-equiv="Content-Type" content="text/html; charset=iso-8859-1">' +
    '</head><body><p>' +
    french +
    '</p></body></html>'
  // No charset, a wrong one, and a right one, which the server converts to UTF-8.
  const labels = [null, 'utf-8', 'us-ascii', 'iso-8859-1']
  const deliver = () =>
    labels.forEach((charset, i) =>
      server.deliver('INBOX', {
        messageId: 'legacy-' + i + '@x',
        subject: 'Ordre de service ' + i,
        date: at(i + 1),
        text: french,
        html,
        latin1: true,
        charset,
      }),
    )
  const read = async (p: ImapProvider) => {
    const { items } = await p.query(account, { view: 'inbox' })
    return Promise.all(items.map(async (thread) => (await p.conversation(account, thread.id))[0]))
  }

  it('opens Latin-1 mail with or without a charset', async () => {
    deliver()
    const p = await connected()
    await sync(p)
    const messages = await read(p)
    expect(messages).toHaveLength(labels.length)
    for (const message of messages) {
      expect(message.text).toContain(french)
      expect(message.text + message.html).not.toContain('\uFFFD')
      expect(message.html).toContain('<p>' + french + '</p>')
    }
  })

  it('opens large Latin-1 mail part by part', async () => {
    deliver()
    const p = await connected()
    const port = server.commandPorts[0]
    const fetch = port.fetch.bind(port)
    vi.spyOn(port, 'fetch').mockImplementation(async (...args) =>
      (await fetch(...args)).map((m) => ({
        ...m,
        ...(args[1].size ? { size: 10_000_001 } : {}),
      })),
    )
    await sync(p)
    const messages = await read(p)
    expect(messages).toHaveLength(labels.length)
    for (const message of messages) {
      expect(message.text).toBe(french)
      expect(message.html).toBe(html)
    }
  })

  it('previews Latin-1 mail with or without a charset', async () => {
    deliver()
    const p = await connected({
      timing: { sentCopyGraceMs: 0, initialBatch: 5, historicalBatch: 5, previews: 5 },
    })
    await sync(p)
    await vi.waitFor(async () =>
      expect(
        (await p.query(account, { view: 'inbox' })).items.map((c) => c.messages[0].preview),
      ).toEqual(labels.map(() => french)),
    )
  })
})

describe('IMAP organization', () => {
  async function inboxMessage(p: ImapProvider) {
    await sync(p)
    const [conversation] = (await p.query(account, { view: 'inbox' })).items
    return conversation.messages[0]
  }
  async function archiveMessages(p: ImapProvider, ids: string[]) {
    const boxes = await p.mailboxes(account)
    const [inbox, archive] = ['inbox', 'archive'].map((r) => boxes.find((b) => b.role === r)!.id)
    const change = { mailboxes: { [inbox]: false, [archive]: true } }
    return p.update(account, Object.fromEntries(ids.map((id) => [id, change])))
  }
  it('moves with MOVE and keeps the message ID through the confirmed move', async () => {
    server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
    const p = await connected()
    const message = await inboxMessage(p)
    const boxes = await p.mailboxes(account)
    const inbox = boxes.find((b) => b.role === 'inbox')!.id
    const archive = boxes.find((b) => b.role === 'archive')!.id
    server.commands.length = 0
    const result = await p.update(account, {
      [message.id]: { mailboxes: { [inbox]: false, [archive]: true } },
    })
    expect(result).toEqual({ updated: [message.id], failures: [] })
    expect(server.commands).toEqual(['SELECT', 'MOVE'])
    expect(server.box('Archive').messages).toHaveLength(1)
    const [moved] = await p.messages(account, [message.id])
    expect(moved.mailboxIds).toEqual({ [archive]: true })
  })
  it('finds a moved message by Message-ID when the server does not report new UIDs', async () => {
    server.capabilities.delete('UIDPLUS')
    server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
    const p = await connected()
    const message = await inboxMessage(p)
    const boxes = await p.mailboxes(account)
    const [inbox, archive] = ['inbox', 'archive'].map((r) => boxes.find((b) => b.role === r)!.id)
    await p.update(account, { [message.id]: { mailboxes: { [inbox]: false, [archive]: true } } })
    expect((await p.messages(account, [message.id]))[0].mailboxIds).toEqual({ [archive]: true })
  })
  it('only considers newly assigned destination UIDs when moving without UIDPLUS', async () => {
    server.capabilities.delete('UIDPLUS')
    server.deliver('INBOX', { messageId: 'a@x', subject: 'A', text: 'Moved' })
    const p = await connected()
    const message = await inboxMessage(p)
    // Not yet indexed, so a header search alone cannot tell these copies apart.
    server.deliver('Archive', { messageId: 'a@x', subject: 'A', text: 'Other' })
    server.commands.length = 0
    expect(await archiveMessages(p, [message.id])).toEqual({ updated: [message.id], failures: [] })
    expect(server.commands.filter((c) => c === 'STATUS')).toHaveLength(1)
    expect((await p.messages(account, [message.id], true))[0].text?.trim()).toBe('Moved')
  })
  it('withholds Undo for duplicate Message-IDs while verifying a unique move in the same batch', async () => {
    server.capabilities.delete('UIDPLUS')
    for (const [i, id] of ['same@x', 'same@x', 'unique@x'].entries())
      server.deliver('INBOX', { messageId: id, subject: 'Mail ' + i, date: at(i) })
    const p = await connected()
    await sync(p)
    const messages = (await p.query(account, { view: 'inbox' })).items.flatMap((c) => c.messages)
    const ids = messages.map((m) => m.id)
    const unique = messages.find((m) => m.subject === 'Mail 2')!
    server.commands.length = 0
    expect(await archiveMessages(p, ids)).toEqual({
      updated: ids,
      undoable: [unique.id],
      failures: [],
    })
    expect(server.commands.filter((c) => c === 'FETCH')).toHaveLength(1)
    expect((await p.messages(account, ids)).map((m) => m.id)).toEqual([unique.id])
    await sync(p)
    expect(
      (await p.query(account, { view: 'archive' })).items.flatMap((c) => c.messages),
    ).toHaveLength(3)
  })
  it.each([
    'missing mapping',
    'reset',
    'mapped reset',
    'concurrent arrival',
    'conflicting metadata',
    'fetch failed',
  ])(
    'keeps a successful move without offering Undo when verification is inconclusive (%s)',
    async (problem) => {
      if (!['missing mapping', 'mapped reset'].includes(problem))
        server.capabilities.delete('UIDPLUS')
      const uid = server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
      const p = await connected()
      const message = await inboxMessage(p)
      if (problem === 'missing mapping') {
        const port = server.commandPorts[0]
        const move = port.move.bind(port)
        vi.spyOn(port, 'move').mockImplementationOnce(async (...args) => {
          await move(...args)
          return {}
        })
      } else if (problem === 'reset' || problem === 'mapped reset') {
        server.hooks.set('MOVE:before', () => server.resetUidValidity('Archive'))
      } else if (problem === 'concurrent arrival') {
        server.hooks.set('MOVE:before', () =>
          server.deliver('Archive', { messageId: 'a@x', subject: 'Other' }),
        )
      } else if (problem === 'conflicting metadata') {
        // The count and Message-ID look right, but this is another message.
        server.hooks.set('MOVE:before', () => {
          server.remove('INBOX', uid)
          server.deliver('Archive', { messageId: 'a@x', subject: 'A', date: at(1), text: 'Other' })
        })
      } else {
        server.hooks.set('FETCH:before', () => {
          throw new ProviderError('network', 'Interrupted')
        })
      }
      expect(await archiveMessages(p, [message.id])).toEqual({
        updated: [message.id],
        undoable: [],
        failures: [],
      })
      expect(await p.messages(account, [message.id])).toEqual([])
      await sync(p)
      expect(server.box('INBOX').messages).toHaveLength(0)
      const archive = (await p.mailboxes(account)).find((box) => box.role === 'archive')!
      expect(archive.totalEmails).toBe(problem === 'concurrent arrival' ? 2 : 1)
      expect(
        (await p.query(account, { view: 'archive' })).items.flatMap((c) => c.messages),
      ).toHaveLength(archive.totalEmails)
    },
  )
  it.each([true, false])(
    'does not trust a repeated destination UID (MOVE available: %s)',
    async (move) => {
      if (!move) server.capabilities.delete('MOVE')
      server.deliver('INBOX', { messageId: 'a@x' })
      server.deliver('INBOX', { messageId: 'b@x' })
      const p = await connected()
      await sync(p)
      const ids = (await p.query(account, { view: 'inbox' })).items.map((c) => c.messages[0].id)
      const port = server.commandPorts[0]
      const method = move ? 'move' : 'copy'
      const transfer = port[method].bind(port)
      vi.spyOn(port, method).mockImplementationOnce(async (uids, path) => {
        const result = await transfer(uids, path)
        return { ...result, uidMap: new Map(uids.map((uid) => [uid, 1])) }
      })
      const result = await archiveMessages(p, ids)
      expect(server.commands).not.toContain('UID EXPUNGE')
      if (move) expect(result).toEqual({ updated: ids, failures: [], undoable: [] })
      else {
        expect(result.updated).toEqual([])
        expect(result.failures).toHaveLength(2)
        expect(server.box('INBOX').messages).toHaveLength(2)
      }
    },
  )
  it('never pairs a source missing from COPYUID with unrelated mail sharing its Message-ID', async () => {
    const uid = server.deliver('INBOX', { messageId: 'same@x', subject: 'Gone', date: at(1) })
    server.deliver('INBOX', { messageId: 'other@x', subject: 'Moved', date: at(2) })
    const p = await connected()
    await sync(p)
    const [moved, gone] = (await p.query(account, { view: 'inbox' })).items.map(
      (c) => c.messages[0],
    )
    const boxes = await p.mailboxes(account)
    const [inbox, archive] = ['inbox', 'archive'].map((r) => boxes.find((b) => b.role === r)!.id)
    // Another device expunges one of the requested messages before the server processes MOVE.
    server.deliver('Archive', { messageId: 'same@x', subject: 'Unrelated' })
    server.hooks.set('MOVE:before', () => server.remove('INBOX', uid))
    const change = { mailboxes: { [inbox]: false, [archive]: true } }
    const result = await p.update(account, { [gone.id]: change, [moved.id]: change })
    expect(await p.messages(account, [gone.id])).toEqual([])
    expect(result.updated).toEqual([moved.id])
    expect(result.failures).toEqual([expect.stringContaining(gone.id)])
  })
  it('emulates MOVE only with UID EXPUNGE, leaving other clients’ pending deletions alone', async () => {
    server.capabilities.delete('MOVE')
    server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
    server.deliver('INBOX', {
      messageId: 'pending@x',
      subject: 'Pending',
      date: at(0),
      flags: ['\\Deleted'],
    })
    const p = await connected()
    await sync(p)
    const message = (await p.query(account, { view: 'inbox' })).items.find(
      (c) => c.subject === 'A',
    )!.messages[0]
    const boxes = await p.mailboxes(account)
    const [inbox, archive] = ['inbox', 'archive'].map((r) => boxes.find((b) => b.role === r)!.id)
    await p.update(account, { [message.id]: { mailboxes: { [inbox]: false, [archive]: true } } })
    expect(server.commands).toContain('COPY')
    expect(server.commands).toContain('UID EXPUNGE')
    expect(server.box('INBOX').messages.map((m) => m.input.subject)).toEqual(['Pending'])
  })
  it('does not start a copy if the reconnected server can no longer remove the original safely', async () => {
    server.deliver('INBOX', { messageId: 'a@x', subject: 'A' })
    const p = await connected()
    const message = await inboxMessage(p)
    const boxes = await p.mailboxes(account)
    const [inbox, archive] = ['inbox', 'archive'].map((r) => boxes.find((b) => b.role === r)!.id)
    server.commandPorts[0].drop()
    server.capabilities.delete('MOVE')
    server.capabilities.delete('UIDPLUS')
    await expect(
      p.update(account, { [message.id]: { mailboxes: { [inbox]: false, [archive]: true } } }),
    ).rejects.toMatchObject({ code: 'unsupported' })
    expect(server.commands).not.toContain('COPY')
    expect(server.box('Archive').messages).toHaveLength(0)
    expect(server.box('INBOX').messages).toHaveLength(1)
  })
  it('refuses to move or permanently delete when that cannot be done safely', async () => {
    server.capabilities.delete('MOVE')
    server.capabilities.delete('UIDPLUS')
    server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
    const p = await connected()
    expect(account.limits?.move).toBeTruthy()
    const message = await inboxMessage(p)
    const boxes = await p.mailboxes(account)
    expect(boxes.every((b) => !b.rights.mayRemoveItems)).toBe(true)
    const [inbox, archive] = ['inbox', 'archive'].map((r) => boxes.find((b) => b.role === r)!.id)
    await expect(
      p.update(account, { [message.id]: { mailboxes: { [inbox]: false, [archive]: true } } }),
    ).rejects.toMatchObject({ code: 'unsupported' })
    await expect(p.update(account, {}, [message.id])).rejects.toMatchObject({ code: 'unsupported' })
    expect(server.box('INBOX').messages).toHaveLength(1)
    expect(server.commands).not.toContain('COPY')
  })
  it('permanently deletes exactly the chosen messages', async () => {
    server.deliver('Trash', { messageId: 'a@x', subject: 'A', date: at(1) })
    server.deliver('Trash', { messageId: 'b@x', subject: 'B', date: at(2), flags: ['\\Deleted'] })
    const p = await connected()
    await sync(p)
    const a = (await p.query(account, { view: 'trash' })).items.find((c) => c.subject === 'A')!
      .messages[0]
    expect(await p.update(account, {}, [a.id])).toEqual({ updated: [a.id], failures: [] })
    expect(server.box('Trash').messages.map((m) => m.input.subject)).toEqual(['B'])
  })
  it('reads current flags before acting and reports a concurrent change as a failure', async () => {
    const uid = server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
    const p = await connected()
    const message = await inboxMessage(p)
    // Another client flags the message between our read and our write.
    server.hooks.set('STORE:before', () => server.setFlags('INBOX', uid, ['\\Flagged']))
    const result = await p.update(account, { [message.id]: { keywords: { $seen: true } } })
    expect(result.failures).toEqual([message.id + ': changed on the server'])
    expect([...server.box('INBOX').messages[0].flags]).toEqual(['\\Flagged'])
    const [current] = await p.messages(account, [message.id])
    expect(current.keywords).toEqual({ $flagged: true })
  })
  it('reports a refused flag change as refused, not as a concurrent change', async () => {
    server.deliver('INBOX', { messageId: 'a@x', subject: 'A', date: at(1) })
    const p = await connected()
    const message = await inboxMessage(p)
    server.refuseStore = true
    const result = await p.update(account, { [message.id]: { keywords: { $seen: true } } })
    expect(result).toEqual({
      updated: [],
      failures: [message.id + ': the server refused the change'],
    })
  })
  it('refuses to delete a folder that still has messages', async () => {
    server.addMailbox('Projects')
    server.deliver('Projects', { messageId: 'p@x', subject: 'P', date: at(1) })
    const p = await connected()
    const id = (await p.mailboxes(account)).find((b) => b.name === 'Projects')!.id
    await expect(p.folder(account, 'delete', id)).rejects.toThrow('still contains messages')
    await p.folder(account, 'rename', id, 'Clients')
    expect(server.boxes.has('Clients')).toBe(true)
    expect((await p.mailboxes(account)).find((b) => b.name === 'Clients')?.id).toBe(id)
  })
})

describe('IMAP drafts and sending', () => {
  const draft = {
    id: 'fb4c0a00-254f-4fb1-965e-96d56ca9ef17',
    accountId: '',
    identityId: 'default',
    to: [alex],
    cc: [],
    bcc: [{ name: 'Secret', email: 'secret@example.net' }],
    subject: 'Grüße',
    html: '<p>Hallo</p>',
    text: 'Hallo',
    attachments: [],
    updatedAt: '2026-09-23T10:00:00.000Z',
    status: 'local' as const,
  }
  it('appends drafts with the Draft flag and confirms them before returning an ID', async () => {
    const p = await connected()
    const id = await p.createDraft(account, {
      ...draft,
      accountId: account.id,
      inReplyTo: ['root@x'],
      references: ['root@x'],
    })
    const stored = server.box('Drafts').messages[0]
    expect([...stored.flags].sort()).toEqual(['\\Draft', '\\Seen'])
    const [message] = await p.messages(account, [id], true)
    expect(message.keywords.$draft).toBe(true)
    expect(message.subject).toBe('Grüße')
    const raw = new TextDecoder().decode(stored.raw)
    expect(raw).toMatch(/^In-Reply-To: <root@x>/m)
    // Drafts keep Bcc so another client resuming the draft still sees it.
    expect(raw).toMatch(/^Bcc:/m)
  })
  it('lists drafts filed in Drafts without the Draft flag, as Gmail saves them', async () => {
    server.capabilities.add('X-GM-EXT-1')
    server.addMailbox('[Gmail]/All Mail', '\\All')
    // Gmail files each draft in Drafts and All Mail, with \Seen but never \Draft.
    const both = (input: Parameters<typeof server.deliver>[1]) => {
      for (const path of ['Drafts', '[Gmail]/All Mail']) server.deliver(path, input)
    }
    both({
      emailId: '201',
      messageId: 'idea@x',
      subject: 'Idea',
      from: [me],
      to: [alex],
      date: at(1),
      text: 'Unfinished',
      flags: ['\\Seen'],
    })
    const root = {
      emailId: '202',
      messageId: 'root@x',
      subject: 'Plans',
      from: [alex],
      to: [me],
      date: at(2),
      text: 'Shall we?',
      flags: ['\\Seen'],
    }
    for (const path of ['INBOX', '[Gmail]/All Mail']) server.deliver(path, root)
    both({
      emailId: '203',
      messageId: 'reply@x',
      references: ['root@x'],
      subject: 'Re: Plans',
      from: [me],
      to: [alex],
      date: at(3),
      text: 'Maybe',
      flags: ['\\Seen'],
    })
    const p = await connected()
    await sync(p)

    const page = await p.query(account, { view: 'drafts' })
    expect(page.total).toBe(2)
    // The Drafts list shows exactly what the folder count promises.
    const listed = unlinkedServerDrafts(page.items, [])
    expect(listed.map((m) => m.subject)).toEqual(['Re: Plans', 'Idea'])

    // In the conversation, the reply is a draft and the message it answers is not.
    const [thread] = (await p.query(account, { view: 'inbox' })).items
    expect(thread.messages.filter(isDraft).map((m) => m.subject)).toEqual(['Re: Plans'])
    expect(thread.from).toEqual([alex])
    const read = await p.conversation(account, thread.id)
    expect(read.map((m) => [m.subject, isDraft(m)])).toEqual([
      ['Plans', false],
      ['Re: Plans', true],
    ])

    // Every location of a draft is one, like Gmail's All Mail copy, for actions and resuming.
    const boxes = await p.mailboxes(account)
    const allMail = boxes.find((b) => b.name === 'All Mail')!.id
    const locations = await p.conversationMetadata(account, [thread.id])
    expect(locations).toHaveLength(4)
    for (const m of locations) expect(isDraft(m)).toBe(m.subject === 'Re: Plans')
    const copy = locations.find((m) => isDraft(m) && m.mailboxIds[allMail])!
    const [resumed] = await p.messages(account, [copy.id], true)
    expect(isDraft(resumed)).toBe(true)
    expect(resumed.text?.trim()).toBe('Maybe')
    // Mail outside Drafts without the flag stays ordinary mail.
    const [received] = await p.messages(account, [locations.find((m) => !isDraft(m))!.id])
    expect(received.keywords).toEqual({ $seen: true })
  })
  it('keeps Bcc recipients in the envelope only', async () => {
    const p = await connected()
    const outgoing = await p.prepareSubmission(
      account,
      { ...draft, accountId: account.id },
      'attempt@example.com',
    )
    // `bcc` only tells a way of sending without an envelope who to add; SMTP never reads it.
    expect(outgoing.envelope).toEqual({
      from: 'me@example.com',
      to: ['alex@example.org', 'secret@example.net'],
      bcc: ['secret@example.net'],
    })
    const raw = new TextDecoder().decode(outgoing.mime)
    expect(raw).not.toMatch(/^Bcc:/im)
    expect(raw).not.toContain('secret@example.net')
    expect(raw).toMatch(/^Message-ID: <attempt@example.com>/m)
    expect(server.commands).not.toContain('APPEND')
  })
  it('sends from an alias in the From header, the envelope and the Message-ID', async () => {
    const p = await connected()
    const aliased = {
      ...account,
      senderName: 'Me',
      aliases: [
        { id: 'hello', email: 'hello@alias.example', name: 'Hello desk' },
        { id: 'custom', email: 'me@custom.example' },
      ],
    }
    expect((await p.identities(aliased)).map((i) => [i.id, i.name, i.email, i.mayDelete])).toEqual([
      ['default', 'Me', 'me@example.com', false],
      ['hello', 'Hello desk', 'hello@alias.example', true],
      // Without a name of its own, an alias uses the account's.
      ['custom', 'Me', 'me@custom.example', true],
    ])
    const outgoing = await p.prepareSubmission(
      aliased,
      { ...draft, accountId: account.id, identityId: 'hello' },
      'attempt@alias.example',
    )
    expect(outgoing.envelope.from).toBe('hello@alias.example')
    const raw = new TextDecoder().decode(outgoing.mime)
    expect(raw).toMatch(/^From: Hello desk <hello@alias\.example>/m)
    expect(raw).not.toContain('me@example.com')
    // A saved draft gets a Message-ID on the alias's domain, never the account's.
    await p.createDraft(aliased, { ...draft, accountId: account.id, identityId: 'custom' })
    const stored = new TextDecoder().decode(server.box('Drafts').messages[0].raw)
    expect(stored).toMatch(/^From: Me <me@custom\.example>/m)
    expect(stored).toMatch(/^Message-ID: <[^@>]+@custom\.example>/m)
  })
  it('refuses to send from an address that is no longer set up', async () => {
    const p = await connected()
    const removed = { ...draft, accountId: account.id, identityId: 'removed' }
    await expect(p.prepareSubmission(account, removed, 'attempt@x')).rejects.toMatchObject({
      code: 'identity',
    })
    await expect(p.createDraft(account, removed)).rejects.toMatchObject({ code: 'identity' })
    expect(server.box('Drafts').messages).toHaveLength(0)
  })
  it('does not duplicate a Sent copy the server already filed', async () => {
    const p = await connected()
    const outgoing = await p.prepareSubmission(
      account,
      { ...draft, accountId: account.id },
      'attempt@example.com',
    )
    server.deliver('Sent', { messageId: 'attempt@example.com', subject: 'Grüße' })
    expect(await p.fileSentCopy(account, outgoing)).toBe('server')
    expect(server.box('Sent').messages).toHaveLength(1)
  })
  it('reports an ambiguous append and reconciles it before appending again', async () => {
    const p = await connected()
    const outgoing = await p.prepareSubmission(
      account,
      { ...draft, accountId: account.id },
      'attempt@example.com',
    )
    // The server stores the copy but the response is lost.
    server.hooks.set('APPEND:after', () => {
      server.commandPorts.at(-1)!.drop()
      throw new ProviderError('network', 'Connection lost.')
    })
    await expect(p.fileSentCopy(account, outgoing)).rejects.toMatchObject({
      code: 'filingUncertain',
    })
    expect(await p.fileSentCopy(account, outgoing)).toBe('server')
    expect(server.box('Sent').messages).toHaveLength(1)
  })
  it('finds its own Sent copy even when the server search index lags behind', async () => {
    server.laggingSearch = true
    const p = await connected()
    const outgoing = await p.prepareSubmission(
      account,
      { ...draft, accountId: account.id },
      'attempt@example.com',
    )
    expect(await p.fileSentCopy(account, outgoing)).toBe('filed')
    expect(await p.fileSentCopy(account, outgoing)).toBe('server')
    expect(server.box('Sent').messages).toHaveLength(1)
  })
  it('asks for a Sent folder instead of guessing when none is mapped', async () => {
    server.boxes.delete('Sent')
    const p = await connected()
    const outgoing = await p.prepareSubmission(
      account,
      { ...draft, accountId: account.id },
      'attempt@example.com',
    )
    await expect(p.fileSentCopy(account, outgoing)).rejects.toMatchObject({ code: 'filing' })
  })
  it('submits through SMTP with the incoming login by default and never claims later proof', async () => {
    const submit = vi.fn().mockResolvedValue({ accepted: ['alex@example.org'], rejected: [] })
    const verify = vi.fn().mockResolvedValue(undefined)
    const p = await connected({ smtp: { submit, verify } })
    await p.verifyOutgoing()
    const outgoing = await p.prepareSubmission(
      account,
      { ...draft, accountId: account.id },
      'attempt@example.com',
    )
    await p.submit(account, outgoing)
    expect(submit.mock.calls[0][0]).toMatchObject({
      host: 'smtp.example.com',
      username: 'me',
      password: 'disposable',
    })
    expect(verify).toHaveBeenCalledTimes(1)
    expect(await p.submissionExists()).toBe(false)
  })
  it('uses separate outgoing credentials when configured', async () => {
    const submit = vi.fn().mockResolvedValue({ accepted: [], rejected: [] })
    const p = await connected({
      config: {
        ...config,
        outgoingSameCredentials: false,
        outgoing: { ...config.outgoing, username: 'smtp-user' },
      },
      outgoingPassword: 'smtp-secret',
      smtp: { submit, verify: vi.fn() },
    })
    await p.submit(
      account,
      await p.prepareSubmission(account, { ...draft, accountId: account.id }, 'x@example.com'),
    )
    expect(submit.mock.calls[0][0]).toMatchObject({
      username: 'smtp-user',
      password: 'smtp-secret',
    })
  })
})
