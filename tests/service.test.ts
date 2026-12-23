import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtemp, readFile, stat, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { safeStorage } from 'electron'
vi.mock('electron', () => ({
  app: { getVersion: () => 'test' },
  safeStorage: {
    isEncryptionAvailable: () => false,
    getSelectedStorageBackend: () => 'basic_text',
    encryptString: (value: string) => Buffer.from('encrypted:' + value),
    decryptString: (value: Buffer) => value.toString().replace(/^encrypted:/, ''),
  },
  dialog: {},
  shell: {},
  Notification: { isSupported: () => false },
}))
import { CONNECTIONS_VERSION, MailService, type Connection } from '../apps/desktop/src/main/service'
import { JsonStore, encryptSecret } from '../apps/desktop/src/main/storage'
import { JmapProvider, JmapError, draftFingerprint } from '../packages/jmap/src'
import {
  type Account,
  type AppEvent,
  type Draft,
  type Mailbox,
  type Message,
} from '../packages/core/src'
import { publicAddress, publicFetch } from '../apps/desktop/src/main/public-fetch'
const account: Account = {
  id: 'account',
  connectionId: 'connection',
  remoteId: 'remote',
  name: 'Test',
  email: 'me@example.com',
  color: '#aaa',
  status: 'connected',
}
const draft: Draft = {
  id: 'fb4c0a00-254f-4fb1-965e-96d56ca9ef17',
  accountId: account.id,
  identityId: 'identity',
  to: [{ name: 'Recipient', email: 'recipient@example.com' }],
  cc: [],
  bcc: [],
  subject: 'Test',
  html: '<p>Hello</p>',
  text: 'Hello',
  attachments: [],
  updatedAt: '2026-09-23T10:00:00.000Z',
  status: 'local',
}
const mail: Message = {
  id: 'message',
  threadId: 'thread',
  accountId: account.id,
  subject: 'Test',
  from: [],
  to: [],
  cc: [],
  bcc: [],
  replyTo: [],
  receivedAt: '2026-09-23T10:00:00Z',
  preview: '',
  keywords: { $seen: true },
  mailboxIds: { inbox: true, custom: true },
  size: 1,
  hasAttachment: false,
}
const boxes = ['inbox', 'archive', 'drafts', 'sent', 'trash', 'custom'].map((id) => ({
  id,
  accountId: account.id,
  name: id,
  role: id === 'custom' ? null : id,
  parentId: null,
  totalEmails: 1,
  unreadEmails: 0,
  rights: {
    mayReadItems: true,
    mayAddItems: true,
    mayRemoveItems: true,
    maySetSeen: true,
    maySetKeywords: true,
    mayCreateChild: true,
    mayRename: true,
    mayDelete: true,
  },
})) satisfies Mailbox[]
let directory: string, service: MailService, store: JsonStore
let events: AppEvent[] = []
beforeEach(async () => {
  directory = await mkdtemp(join(tmpdir(), 'inlark-test-'))
  store = new JsonStore(directory)
  events = []
  service = new MailService(store, (event) => events.push(event))
  await service.init()
  vi.spyOn(JmapProvider.prototype, 'connect').mockResolvedValue([account])
  vi.spyOn(JmapProvider.prototype, 'identities').mockResolvedValue([
    { id: 'identity', accountId: account.id, name: 'Me', email: account.email },
  ])
  vi.spyOn(JmapProvider.prototype, 'subscribe').mockReturnValue(() => {})
  vi.spyOn(JmapProvider.prototype, 'mailboxes').mockResolvedValue(boxes)
  vi.spyOn(JmapProvider.prototype, 'query').mockResolvedValue({ items: [], total: 0 })
  vi.spyOn(JmapProvider.prototype, 'conversationMetadata').mockResolvedValue([mail])
  vi.spyOn(JmapProvider.prototype, 'messages').mockResolvedValue([mail])
  vi.spyOn(JmapProvider.prototype, 'createDraft').mockResolvedValue('created')
  vi.spyOn(JmapProvider.prototype, 'update').mockImplementation(async (_a, updates) => ({
    updated: Object.keys(updates),
    failures: [],
  }))
  await service.connect({
    config: { protocol: 'jmap', serverUrl: 'https://mail.example', username: 'test' },
    password: 'disposable',
    name: 'Test',
    remember: false,
    connectionId: 'connection',
  })
})
afterEach(async () => {
  service.dispose()
  vi.restoreAllMocks()
  await rm(directory, { recursive: true, force: true })
})
describe('durable mail operations', () => {
  it('keeps the title bar preference across restarts in either mode', async () => {
    for (const systemTitleBar of [true, false]) {
      await service.setSettings({ ...service.settings, systemTitleBar })
      service.dispose()
      service = new MailService(new JsonStore(directory), () => {})
      await service.init()
      expect((await service.bootstrap()).settings.systemTitleBar).toBe(systemTitleBar)
    }
  })

  it('archives without removing unrelated folder memberships', async () => {
    const result = await service.mutate({
      targets: [{ accountId: account.id, threadId: 'thread' }],
      action: 'archive',
    })
    const update = vi.mocked(JmapProvider.prototype.update).mock.calls.at(-1)![1]
    expect(update.message).toEqual({ mailboxes: { inbox: false, archive: true } })
    expect(result.undoId).toBeTruthy()
  })
  it('counts completed moves without offering Undo for unverified destinations or empty updates', async () => {
    for (const updated of [['message'], []]) {
      vi.mocked(JmapProvider.prototype.update).mockImplementationOnce(async () => ({
        updated,
        undoable: [],
        failures: [],
      }))
      const result = await service.mutate({
        targets: [{ accountId: account.id, threadId: 'thread' }],
        action: 'archive',
      })
      expect(result).toEqual({ changed: updated.length, failures: [] })
    }
  })
  it('offers Undo only for the verified subset of a batch of moved messages', async () => {
    vi.mocked(JmapProvider.prototype.conversationMetadata).mockResolvedValueOnce([
      mail,
      { ...mail, id: 'unverified' },
    ])
    const update = vi.mocked(JmapProvider.prototype.update).mockImplementationOnce(async () => ({
      updated: ['message', 'unverified'],
      undoable: ['message'],
      failures: [],
    }))
    const result = await service.mutate({
      targets: [{ accountId: account.id, threadId: 'thread' }],
      action: 'archive',
    })
    expect(result).toMatchObject({ changed: 2, undoable: 1, failures: [] })
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValueOnce([
      { ...mail, mailboxIds: { archive: true, custom: true } },
    ])
    const undone = await service.undo(result.undoId!)
    expect(undone).toEqual({ changed: 1, failures: [] })
    expect(vi.mocked(JmapProvider.prototype.messages).mock.calls.at(-1)?.[1]).toEqual(['message'])
    expect(Object.keys(update.mock.calls.at(-1)![1])).toEqual(['message'])
  })
  it('serializes overlapping changes to one account so neither sees stale state', async () => {
    let state = 's0'
    vi.spyOn(JmapProvider.prototype, 'getStateToken').mockImplementation(() => state)
    vi.mocked(JmapProvider.prototype.update).mockImplementation(
      async (_account, updates, _destroy, expected) => {
        await new Promise((resolve) => setTimeout(resolve, 10))
        if (expected !== state) return { updated: [], failures: ['stateMismatch'] }
        state = 's' + (Number(state.slice(1)) + 1)
        return { updated: Object.keys(updates), failures: [] }
      },
    )
    const target = [{ accountId: account.id, threadId: 'thread' }]
    // Archiving in the reader opens the next conversation, which is marked read at once.
    const [archive, read] = await Promise.all([
      service.mutate({ targets: target, action: 'archive' }),
      service.mutate({ targets: target, action: 'unread' }),
    ])
    expect(archive.failures).toEqual([])
    expect(read.failures).toEqual([])
    expect(state).toBe('s2')
  })
  it('preserves drafts across service restart with private permissions', async () => {
    await service.saveDraft(draft)
    expect((await stat(join(directory, 'drafts.json'))).mode & 0o777).toBe(0o600)
    service.dispose()
    service = new MailService(new JsonStore(directory), () => {})
    await service.init()
    expect((await service.drafts())[0].text).toBe('Hello')
  })
  it('rejects a stale redacted draft even after unlocking the original', async () => {
    await service.encryption.vault.create('test-vault-password')
    await service.saveDraft({ ...draft, encryption: 'encrypt', serverId: 'original' })
    await service.lockEncryption()
    const [redacted] = await service.drafts()
    expect(redacted).toMatchObject({ text: '', locked: true })
    service.dispose()
    service = new MailService(store, () => {}, {
      crypto: () => ({ call: vi.fn(), close: vi.fn() }),
    })
    await service.init()
    expect(await service.resumeDraft(account.id, 'original')).toMatchObject({ locked: true })
    // Key setup can unlock the vault before MailService has loaded the protected drafts.
    await service.encryption.vault.unlock('test-vault-password')
    await expect(service.saveDraft({ ...redacted, locked: undefined })).rejects.toThrow('Unlock')
    await service.unlockEncryption('test-vault-password')
    await expect(service.saveDraft(redacted)).rejects.toThrow('reopen')
    expect((await service.drafts())[0].text).toBe('Hello')
    expect((await service.drafts())[0].locked).toBeFalsy()
    expect(service.encryption.vault.json<Draft>('draft:' + draft.id)?.text).toBe('Hello')
  })
  it('reconnects after restart with an explicitly remembered local password', async () => {
    await service.connect({
      config: { protocol: 'jmap', serverUrl: 'https://mail.example', username: 'test' },
      password: 'disposable',
      name: 'Test',
      remember: true,
      connectionId: 'connection',
    })
    const path = join(directory, 'connections.json')
    expect((await stat(directory)).mode & 0o777).toBe(0o700)
    expect((await stat(path)).mode & 0o777).toBe(0o600)
    expect(JSON.parse(await readFile(path, 'utf8'))).toMatchObject({
      version: 2,
      data: [
        {
          localSecret: 'disposable',
          config: { protocol: 'jmap', serverUrl: 'https://mail.example' },
        },
      ],
    })
    service.dispose()
    service = new MailService(new JsonStore(directory), () => {})
    await service.init()
    await vi.waitFor(() => expect(service.accounts[0].status).toBe('connected'))
    expect(service.accounts[0].sessionOnly).toBe(false)
  })
  it('updates the window in saved order as logins finish after bootstrap', async () => {
    service.dispose()
    const saved = [account, { ...account, id: 'second', connectionId: 'other' }]
    await store.write(
      'connections',
      saved.map((a) => ({
        id: a.connectionId,
        name: a.name,
        config: { protocol: 'jmap', serverUrl: 'https://mail.example', username: a.email },
        localSecret: 'disposable',
        accounts: [a],
      })),
      CONNECTIONS_VERSION,
    )
    const finish: ((accounts: Account[]) => void)[] = []
    vi.mocked(JmapProvider.prototype.connect).mockImplementation(
      () => new Promise((resolve) => finish.push(resolve)),
    )
    let shown: Account[] = []
    service = new MailService(store, (event) => {
      if (event.type === 'accounts') shown = event.accounts
    })
    await service.init()
    shown = (await service.bootstrap()).accounts
    const statuses = () => shown.map((a) => a.status)
    expect(statuses()).toEqual(['connecting', 'connecting'])
    // The second login finishes first. Neither the sidebar nor the fallback sender should move.
    finish[1]([{ ...saved[1] }])
    await vi.waitFor(() => expect(statuses()).toEqual(['connecting', 'connected']))
    finish[0]([{ ...saved[0] }])
    await vi.waitFor(() => expect(statuses()).toEqual(['connected', 'connected']))
    expect(shown.map((a) => a.id)).toEqual(saved.map((a) => a.id))
    const logins = await store.read<Connection[]>('connections', [], {
      version: CONNECTIONS_VERSION,
    })
    expect(logins.map((c) => c.id)).toEqual(saved.map((a) => a.connectionId))
  })
  it('keeps the chosen avatar across reconnects and restarts', async () => {
    await service.connect({
      config: { protocol: 'jmap', serverUrl: 'https://mail.example', username: 'test' },
      password: 'disposable',
      name: 'Test',
      remember: true,
      connectionId: 'connection',
    })
    const appearance = { seed: 'a1b2c3d4', image: 'data:image/png;base64,iVBORw0KGgo=' }
    await service.updateAccount(account.id, appearance)
    await service.reconnect('connection')
    expect(service.accounts[0]).toMatchObject(appearance)
    service.dispose()
    service = new MailService(new JsonStore(directory), () => {})
    await service.init()
    await vi.waitFor(() => expect(service.accounts[0].status).toBe('connected'))
    expect(service.accounts[0]).toMatchObject(appearance)
  })
  it('does not restore a removed account when a pending reconnect finishes', async () => {
    let finish!: (accounts: Account[]) => void
    vi.mocked(JmapProvider.prototype.connect).mockImplementationOnce(
      () => new Promise((resolve) => (finish = resolve)),
    )
    const reconnect = service.reconnect(account.connectionId)
    await service.disconnect(account.connectionId)
    finish([account])
    await expect(reconnect).rejects.toThrow('removed')
    expect(service.accounts).toEqual([])
    expect(await store.read('connections', [], { version: 2 })).toEqual([])
  })
  it('disposes a pending reconnect that finishes after shutdown', async () => {
    let finish!: (accounts: Account[]) => void
    vi.mocked(JmapProvider.prototype.connect).mockImplementationOnce(
      () => new Promise((resolve) => (finish = resolve)),
    )
    const dispose = vi.spyOn(JmapProvider.prototype, 'dispose')
    const reconnect = service.reconnect(account.connectionId)
    service.dispose()
    finish([account])
    await expect(reconnect).rejects.toThrow('closing')
    expect(dispose).toHaveBeenCalledTimes(2)
    expect(JmapProvider.prototype.subscribe).toHaveBeenCalledTimes(1)
  })
  it('refuses a picture whose contents do not match its type', async () => {
    const html = 'data:image/png;base64,' + Buffer.from('<svg onload=alert(1)>').toString('base64')
    await expect(service.updateAccount(account.id, { image: html })).rejects.toThrow(
      'could not be read',
    )
    expect(service.accounts[0].image).toBeUndefined()
  })
  it('does not save the password for session-only login', async () => {
    const connection = JSON.parse(await readFile(join(directory, 'connections.json'), 'utf8'))
      .data[0]
    expect(connection.secret).toBeUndefined()
    expect(connection.localSecret).toBeUndefined()
  })
  it('moves a local password to secure storage when a keyring becomes available', async () => {
    const input = {
      config: { protocol: 'jmap', serverUrl: 'https://mail.example', username: 'test' },
      password: 'disposable',
      name: 'Test',
      remember: true,
      connectionId: 'connection',
    }
    await service.connect(input)
    vi.spyOn(safeStorage, 'isEncryptionAvailable').mockReturnValue(true)
    vi.spyOn(safeStorage, 'getSelectedStorageBackend').mockReturnValue('gnome_libsecret')
    await service.reconnect('connection')
    const connection = JSON.parse(await readFile(join(directory, 'connections.json'), 'utf8'))
      .data[0]
    expect(connection.localSecret).toBeUndefined()
    expect(connection.secret).toBe(Buffer.from('encrypted:disposable').toString('base64'))
  })
  it('never resubmits an ambiguous send, including after restart', async () => {
    const submit = vi
      .spyOn(JmapProvider.prototype, 'submit')
      .mockRejectedValue(new JmapError('network', 'Response lost'))
    vi.spyOn(JmapProvider.prototype, 'submissionExists').mockResolvedValue(false)
    expect((await service.send(draft)).status).toBe('uncertain')
    expect((await service.send(draft)).status).toBe('uncertain')
    expect(submit).toHaveBeenCalledTimes(1)
    const persisted = await store.read<any[]>('submissions', [])
    expect(persisted[0].state).toBe('uncertain')
    await service.saveDraft({ ...draft, text: 'Newer UI autosave' })
    expect((await service.drafts())[0].status).toBe('uncertain')
  })
  it('submits only once when two send requests overlap the initial draft save', async () => {
    const submit = vi
      .spyOn(JmapProvider.prototype, 'submit')
      .mockResolvedValue({ accepted: ['recipient@example.com'], rejected: [] })
    const attempts = await Promise.allSettled([service.send(draft), service.send(draft)])
    expect(submit).toHaveBeenCalledTimes(1)
    expect(attempts[0]).toMatchObject({ status: 'fulfilled', value: { status: 'sent' } })
    expect(attempts[1]).toMatchObject({ status: 'rejected' })
    expect((await service.drafts())[0].status).toBe('sent')
  })
  it('does not send an older revision or silently substitute a newer queued edit', async () => {
    const submit = vi
      .spyOn(JmapProvider.prototype, 'submit')
      .mockResolvedValue({ accepted: ['recipient@example.com'], rejected: [] })
    const edit = { ...draft, text: 'Not approved', updatedAt: '2026-09-23T10:01:00.000Z' }
    const saving = service.saveDraft(edit)
    await expect(service.send(draft)).rejects.toThrow('newer')
    await saving
    await expect(service.holdSend(draft)).rejects.toThrow('newer')
    expect(await service.drafts()).toEqual([edit])
    expect(await service.heldSends()).toEqual([])
    expect(submit).not.toHaveBeenCalled()
  })
  it('reconciles a lost send response using server submission records', async () => {
    vi.spyOn(JmapProvider.prototype, 'submit').mockRejectedValue(
      new JmapError('network', 'Response lost'),
    )
    vi.spyOn(JmapProvider.prototype, 'submissionExists').mockResolvedValue(true)
    await service.send(draft)
    expect((await service.reconcile(draft.id)).status).toBe('sent')
    expect((await service.drafts())[0].status).toBe('sent')
  })
  it('retains the draft after an explicit server rejection and allows a deliberate retry', async () => {
    const submit = vi
      .spyOn(JmapProvider.prototype, 'submit')
      .mockRejectedValueOnce(new JmapError('submissionRejected', 'Recipient rejected'))
      .mockResolvedValue({ accepted: ['recipient@example.com'], rejected: [] })
    await expect(service.send(draft)).rejects.toThrow('Recipient rejected')
    expect((await service.drafts())[0].text).toBe('Hello')
    expect((await service.send(draft)).status).toBe('sent')
    expect(submit).toHaveBeenCalledTimes(2)
  })
  it('keeps the local copy when another client edits the server draft', async () => {
    const saved = await service.syncDraft({
      ...draft,
      serverId: 'original',
      serverFingerprint: 'different',
    })
    expect(saved.status).toBe('error')
    expect(saved.text).toBe('Hello')
    expect(JmapProvider.prototype.createDraft).not.toHaveBeenCalled()
  })
  it.each([{ replacement: [] }, { replacement: [{ ...mail, id: 'created' }] }])(
    'keeps the previous draft if its replacement is missing or no longer a draft (%#)',
    async ({ replacement }) => {
      const original = { ...mail, id: 'original', keywords: { $draft: true } }
      vi.mocked(JmapProvider.prototype.messages).mockImplementation(async (_a, [id]) =>
        id === original.id ? [original] : replacement,
      )
      const result = await service.syncDraft({
        ...draft,
        serverId: original.id,
        serverFingerprint: draftFingerprint(original),
      })
      expect(result).toMatchObject({ status: 'error', text: 'Hello', serverId: original.id })
      expect(JmapProvider.prototype.update).not.toHaveBeenCalled()
    },
  )
  it.each([false, true])(
    'keeps JMAP replacement IDs through delayed saves (encrypted: %s)',
    async (encrypted) => {
      const remote = new Map<string, { message: Message; raw: Uint8Array }>()
      if (encrypted) {
        await service.encryption.vault.create('test-vault-password')
        const fixture = await readFile(
          new URL('./fixtures/openpgp/encrypted-signed.eml', import.meta.url),
        )
        vi.spyOn(service.encryption, 'compose').mockImplementation(async (_draft, _own, id) =>
          Buffer.concat([Buffer.from('X-Draft-Revision: ' + id + '\r\n'), fixture]),
        )
      }
      let revision = 0
      vi.mocked(JmapProvider.prototype.createDraft).mockImplementation(
        async (_account, input, _messageId, mime) => {
          const id = 'revision-' + ++revision
          remote.set(id, {
            message: {
              ...mail,
              id,
              subject: input.subject,
              to: input.to,
              html: input.html,
              text: input.text,
              keywords: { $draft: true, $seen: true },
            },
            raw: mime || Buffer.from('Content-Type: text/plain\r\n\r\n' + input.text),
          })
          return id
        },
      )
      vi.mocked(JmapProvider.prototype.messages).mockImplementation(async (_account, ids) =>
        ids.flatMap((id) => (remote.has(id) ? [remote.get(id)!.message] : [])),
      )
      vi.spyOn(JmapProvider.prototype, 'rawMessage').mockImplementation(
        async (_account, id) => remote.get(id)!.raw,
      )
      vi.mocked(JmapProvider.prototype.update).mockImplementation(async (_a, _changes, ids) => {
        for (const id of ids || []) remote.delete(id)
        return { updated: [], failures: [] }
      })
      const first = await service.syncDraft(draft)
      const second = await service.syncDraft({
        ...first,
        encryption: encrypted ? 'encrypt' : undefined,
        text: 'Second revision',
        updatedAt: '2026-09-23T10:01:00.000Z',
      })
      expect(second.status).toBe('synced')
      expect(remote.has(first.serverId!)).toBe(false)
      // The next edit was captured before the replacement reply reached the composer.
      const third = await service.syncDraft({
        ...second,
        serverId: first.serverId,
        serverFingerprint: first.serverFingerprint,
        text: 'Third revision',
        updatedAt: '2026-09-23T10:02:00.000Z',
      })
      expect(third.status).toBe('synced')
      expect([...remote.keys()]).toEqual([third.serverId])
      if (encrypted) {
        expect(third.serverFingerprint).toMatch(/^[a-f0-9]{64}$/)
        expect(await readFile(join(directory, 'drafts.json'), 'utf8')).not.toContain(
          'Third revision',
        )
      }
      vi.spyOn(JmapProvider.prototype, 'submit').mockResolvedValue({
        accepted: ['recipient@example.com'],
        rejected: [],
      })
      expect(
        (
          await service.send({
            ...third,
            serverId: first.serverId,
            serverFingerprint: first.serverFingerprint,
          })
        ).status,
      ).toBe('sent')
    },
  )

  it('does not undo over a subsequent change from another client', async () => {
    const result = await service.mutate({
      targets: [{ accountId: account.id, threadId: 'thread' }],
      action: 'archive',
    })
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([
      { ...mail, mailboxIds: { custom: true, trash: true } },
    ])
    vi.mocked(JmapProvider.prototype.update).mockClear()
    const undone = await service.undo(result.undoId!)
    expect(undone.changed).toBe(0)
    expect(undone.failures.join()).toContain('changed since')
    expect(vi.mocked(JmapProvider.prototype.update).mock.calls[0][1]).toEqual({})
  })
  it('recovers a crash during submission and preserves the immutable attempted content', async () => {
    await service.saveDraft({ ...draft, status: 'sending' })
    await store.write('submissions', [
      {
        draftId: draft.id,
        accountId: account.id,
        emailId: 'created',
        state: 'submitting',
        at: draft.updatedAt,
      },
    ])
    service.dispose()
    service = new MailService(new JsonStore(directory), () => {})
    await service.init()
    expect((await service.drafts())[0].status).toBe('uncertain')
    await service.saveDraft({
      ...draft,
      text: 'stale renderer write',
      updatedAt: new Date().toISOString(),
    })
    expect((await service.drafts())[0].text).toBe('Hello')
  })
  it('keeps a partially accepted draft immutable after a crash before its final save', async () => {
    await service.saveDraft({
      ...draft,
      cc: [{ name: 'Sam', email: 'sam@example.org' }],
      status: 'sending',
    })
    await store.write('submissions', [
      {
        draftId: draft.id,
        accountId: account.id,
        state: 'partial',
        accepted: ['sam@example.org'],
        rejected: [{ email: draft.to[0].email, reason: 'Rejected' }],
        at: draft.updatedAt,
      },
    ])
    service.dispose()
    service = new MailService(store, () => {})
    await service.init()
    await service.saveDraft({ ...draft, text: 'Late autosave' })
    expect((await service.drafts())[0]).toMatchObject({ status: 'sent', text: 'Hello' })
    expect(await service.recoverRejected(draft.id)).toMatchObject({
      text: 'Hello',
      to: draft.to,
      cc: [],
    })
  })
  it('makes a rejected send editable after a crash before its final draft save', async () => {
    await service.saveDraft({ ...draft, status: 'sending' })
    await store.write('submissions', [
      { draftId: draft.id, accountId: account.id, state: 'rejected', at: draft.updatedAt },
    ])
    service.dispose()
    service = new MailService(store, () => {})
    await service.init()
    expect((await service.drafts())[0]).toMatchObject({ status: 'error', text: 'Hello' })
  })
  it('does not send or delete a server draft changed by another client', async () => {
    const submit = vi
      .spyOn(JmapProvider.prototype, 'submit')
      .mockResolvedValue({ accepted: ['recipient@example.com'], rejected: [] })
    await expect(
      service.send({ ...draft, serverId: 'original', serverFingerprint: 'different' }),
    ).rejects.toThrow('another client')
    expect(submit).not.toHaveBeenCalled()
    expect(JmapProvider.prototype.update).not.toHaveBeenCalled()
    expect((await service.drafts())[0].text).toBe('Hello')
  })
  it('returns successful accounts and explicitly identifies an unavailable account', async () => {
    const second = { ...account, id: 'second', connectionId: 'other', remoteId: 'other' }
    vi.mocked(JmapProvider.prototype.connect).mockResolvedValue([second])
    await service.connect({
      config: { protocol: 'jmap', serverUrl: 'https://mail.example', username: 'second' },
      password: 'disposable',
      name: 'Second',
      remember: false,
      connectionId: 'other',
    })
    vi.mocked(JmapProvider.prototype.query).mockImplementation(async (a) => {
      if (a.id === account.id) throw new JmapError('network', 'Offline')
      return { items: [], total: 12 }
    })
    const result = await service.query({ view: 'inbox' })
    expect(result.total).toBe(12)
    expect(result.failedAccounts).toEqual([account.id])
  })
  it('synchronizes a closed offline draft on the next connected refresh', async () => {
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([
      { ...mail, id: 'created', keywords: { $draft: true } },
    ])
    await service.saveDraft(draft)
    await service.refresh()
    expect((await service.drafts())[0].status).toBe('synced')
    expect(JmapProvider.prototype.createDraft).toHaveBeenCalledTimes(1)
  })
  it('does not recreate a draft deleted while an earlier background upload is running', async () => {
    const later = { ...draft, id: '4167dd7d-1562-4c7f-9f3c-6351b879ffd7' }
    await service.saveDraft(draft)
    await service.saveDraft(later)
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([
      { ...mail, id: 'created', keywords: { $draft: true } },
    ])
    vi.mocked(JmapProvider.prototype.createDraft).mockImplementationOnce(async () => {
      await service.deleteDraft(later.id)
      return 'created'
    })
    await service.refresh()
    expect((await service.drafts()).map((d) => d.id)).toEqual([draft.id])
    expect(JmapProvider.prototype.createDraft).toHaveBeenCalledTimes(1)
  })
  it.each([false, true])(
    'saves edits during an older upload and keeps them after it finishes (failed: %s)',
    async (failed) => {
      const edit = { ...draft, text: 'New text', updatedAt: '2026-09-23T10:01:00.000Z' }
      const remote = { ...mail, id: 'created', keywords: { $draft: true } }
      vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([remote])
      let during: Draft[] = []
      vi.mocked(JmapProvider.prototype.createDraft).mockImplementationOnce(async () => {
        await service.saveDraft(edit)
        during = await store.read('drafts', [])
        if (failed) throw new JmapError('network', 'Offline')
        return remote.id
      })
      const result = await service.syncDraft(draft)
      expect(during).toEqual([edit])
      expect(result).toMatchObject(edit)
      expect(await store.read('drafts', [])).toMatchObject([edit])
      expect(result.serverId).toBe(failed ? undefined : remote.id)
      expect(result.serverFingerprint).toBe(failed ? undefined : draftFingerprint(remote))
      await service.saveDraft(draft)
      expect((await service.drafts())[0].text).toBe('New text')
    },
  )
  it('keeps edits protected when encryption is enabled during an earlier upload', async () => {
    await service.encryption.vault.create('test-vault-password')
    const text = 'Private revision'
    vi.mocked(JmapProvider.prototype.createDraft).mockImplementationOnce(async () => {
      await service.saveDraft({
        ...draft,
        encryption: 'encrypt',
        text,
        updatedAt: '2026-09-23T10:01:00.000Z',
      })
      return 'created'
    })
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([
      { ...mail, id: 'created', keywords: { $draft: true } },
    ])
    const result = await service.syncDraft(draft)
    expect(result).toMatchObject({
      text,
      encryption: 'encrypt',
      status: 'local',
      serverId: 'created',
    })
    expect(service.encryption.vault.json<Draft>('draft:' + draft.id)).toMatchObject({
      text,
      serverId: 'created',
    })
    expect(await readFile(join(directory, 'drafts.json'), 'utf8')).not.toContain(text)
  })
  it('chains a second sync to the revision returned by the first upload', async () => {
    let finish!: (id: string) => void
    const create = vi.mocked(JmapProvider.prototype.createDraft)
    create.mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)))
    create.mockResolvedValueOnce('second')
    vi.mocked(JmapProvider.prototype.messages).mockImplementation(async (_a, [id]) => [
      { ...mail, id, keywords: { $draft: true } },
    ])
    const upload = service.syncDraft(draft)
    await vi.waitFor(() => expect(finish).toBeDefined())
    const edit = { ...draft, text: 'New text', updatedAt: '2026-09-23T10:01:00.000Z' }
    const next = service.syncDraft(edit)
    await vi.waitFor(async () => expect((await service.drafts())[0].text).toBe(edit.text))
    expect(create).toHaveBeenCalledTimes(1)
    finish('first')
    await upload
    expect(await next).toMatchObject({ serverId: 'second', status: 'synced', text: edit.text })
    expect(create.mock.calls[1][1].serverId).toBe('first')
    expect(vi.mocked(JmapProvider.prototype.update).mock.calls.at(-1)?.[2]).toEqual(['first'])
  })
  it('discards the revision being uploaded and rejects late saves and sends', async () => {
    let finish!: (id: string) => void
    vi.mocked(JmapProvider.prototype.createDraft).mockImplementationOnce(
      () => new Promise((resolve) => (finish = resolve)),
    )
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([
      { ...mail, id: 'created', keywords: { $draft: true } },
    ])
    const upload = service.syncDraft(draft)
    await vi.waitFor(() => expect(finish).toBeDefined())
    const discard = service.deleteDraft(draft.id)
    finish('created')
    await Promise.all([upload, discard])
    expect(vi.mocked(JmapProvider.prototype.update).mock.calls.at(-1)?.[2]).toEqual(['created'])
    await expect(service.saveDraft(draft)).rejects.toThrow('discarded')
    await expect(service.send(draft)).rejects.toThrow('discarded')
    expect(await service.drafts()).toEqual([])
    expect(await store.read('drafts', [])).toEqual([])
  })
  it('allows editing again if the server refuses a discard', async () => {
    const remote = { ...mail, keywords: { $draft: true } }
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([remote])
    vi.mocked(JmapProvider.prototype.update).mockResolvedValueOnce({
      updated: [],
      failures: ['Read-only'],
    })
    await service.saveDraft({
      ...draft,
      serverId: remote.id,
      serverFingerprint: draftFingerprint(remote),
    })
    await expect(service.deleteDraft(draft.id)).rejects.toThrow('preserved')
    const edited = await service.saveDraft({ ...draft, text: 'Still editable' })
    expect(edited).toMatchObject({ text: 'Still editable', serverId: remote.id })
  })
  it('uses the forwarded draft’s attachment disposition when uploading server blobs', async () => {
    vi.spyOn(JmapProvider.prototype, 'download').mockResolvedValue(Buffer.from('picture'))
    vi.spyOn(JmapProvider.prototype, 'upload').mockResolvedValue('uploaded')
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([
      { ...mail, id: 'created', keywords: { $draft: true } },
    ])
    const [image] = await service.stageRemoteAttachments(account.id, [
      { name: 'image.png', type: 'image/png', size: 7, blobId: 'original', cid: 'picture' },
    ])
    const saved = await service.syncDraft({ ...draft, attachments: [{ ...image, cid: undefined }] })
    expect(saved.status).toBe('synced')
    expect(saved.attachments[0].blobId).toBe('uploaded')
    expect(saved.attachments[0].cid).toBeUndefined()
  })
  it.each([false, true])(
    'releases a removed attachment only after the last draft drops it (protected: %s)',
    async (encrypted) => {
      if (encrypted) await service.encryption.vault.create('test-vault-password')
      vi.spyOn(JmapProvider.prototype, 'download').mockResolvedValue(Buffer.from('picture'))
      const attachments = await service.stageRemoteAttachments(
        account.id,
        [{ name: 'image.png', type: 'image/png', size: 7, blobId: 'original' }],
        encrypted,
      )
      const first: Draft = { ...draft, encryption: encrypted ? 'encrypt' : undefined, attachments }
      const second = { ...first, id: '4167dd7d-1562-4c7f-9f3c-6351b879ffd7' }
      await service.saveDraft(first)
      await service.saveDraft(second)
      await service.saveDraft({ ...first, attachments: [] })
      const id = attachments[0].id
      expect(await service.readStagedAttachment(id)).toEqual(Buffer.from('picture'))
      await service.saveDraft({ ...second, attachments: [] })
      await expect(service.readStagedAttachment(id)).rejects.toThrow('missing')
      await expect(stat(join(directory, 'attachments', id))).rejects.toMatchObject({
        code: 'ENOENT',
      })
      expect(service.encryption.vault.ids('attachment:')).toEqual([])
      expect(await store.read('staging', [])).toEqual([])
    },
  )
  it('recovers a completed submission when its final local draft write failed', async () => {
    const submit = vi
      .spyOn(JmapProvider.prototype, 'submit')
      .mockResolvedValue({ accepted: ['recipient@example.com'], rejected: [] })
    const write = store.write.bind(store)
    const failingWrite = vi.spyOn(store, 'write').mockImplementation((name, data) => {
      if (name === 'drafts' && (data as Draft[]).some((d) => d.status === 'sent'))
        return Promise.reject(new Error('Disk full'))
      return write(name, data)
    })
    expect((await service.send(draft)).status).toBe('sent')
    failingWrite.mockRestore()
    service.dispose()
    service = new MailService(new JsonStore(directory), () => {})
    await service.init()
    expect((await service.drafts())[0]).toMatchObject({
      status: 'sent',
      text: '',
      html: '',
      attachments: [],
    })
    expect((await service.reconcile(draft.id)).status).toBe('sent')
    expect(submit).toHaveBeenCalledTimes(1)
  })
  it('preserves a message sent by another client when discarding the stale local draft', async () => {
    const remote = { ...mail, keywords: { $seen: true }, text: 'Hello' }
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([remote])
    await service.saveDraft({
      ...draft,
      serverId: remote.id,
      serverFingerprint: draftFingerprint(remote),
    })
    await service.deleteDraft(draft.id)
    expect(JmapProvider.prototype.update).not.toHaveBeenCalled()
    expect(await service.drafts()).toEqual([])
  })
  it('deletes a server-only draft but never a message sent meanwhile', async () => {
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([
      { ...mail, keywords: { $draft: true } },
    ])
    await service.deleteServerDraft(account.id, mail.id)
    expect(vi.mocked(JmapProvider.prototype.update).mock.calls.at(-1)!.slice(1, 3)).toEqual([
      {},
      [mail.id],
    ])
    vi.mocked(JmapProvider.prototype.update).mockClear()
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([mail])
    await expect(service.deleteServerDraft(account.id, mail.id)).rejects.toThrow(
      'no longer a draft',
    )
    expect(JmapProvider.prototype.update).not.toHaveBeenCalled()
  })
  it('does not recreate a draft deleted or sent in another client without a decision', async () => {
    for (const remote of [[], [{ ...mail, keywords: { $seen: true } }]]) {
      vi.mocked(JmapProvider.prototype.messages).mockResolvedValue(remote)
      const result = await service.syncDraft({
        ...draft,
        serverId: 'original',
        serverFingerprint: 'previous',
      })
      expect(result.status).toBe('error')
      expect(result.error).toContain('another client')
      expect(result.text).toBe('Hello')
    }
    expect(JmapProvider.prototype.createDraft).not.toHaveBeenCalled()
  })
  it('never silently stores weakly encrypted credentials', () => {
    expect(() => encryptSecret('secret')).toThrow('Secure credential storage is unavailable')
  })
  it('preserves the account and all drafts if a locked draft prevents removal', async () => {
    await service.encryption.vault.create('test-vault-password')
    await service.saveDraft(draft)
    await service.saveDraft({
      ...draft,
      id: '4167dd7d-1562-4c7f-9f3c-6351b879ffd7',
      encryption: 'encrypt',
    })
    await service.lockEncryption()
    await expect(service.disconnect(account.connectionId)).rejects.toThrow('Unlock')
    expect(await service.drafts()).toHaveLength(2)
    expect(await service.mailboxes(account.id)).toEqual(boxes)
    expect(await service.connectionSettings(account.connectionId)).toMatchObject({ name: 'Test' })
  })
  it('keeps both copies when discarding a draft with an attachment still in a locked vault', async () => {
    await service.encryption.vault.create('test-vault-password')
    vi.spyOn(JmapProvider.prototype, 'download').mockResolvedValue(Buffer.from('picture'))
    const attachments = await service.stageRemoteAttachments(
      account.id,
      [{ name: 'image.png', type: 'image/png', size: 7, blobId: 'original' }],
      true,
    )
    const remote = { ...mail, keywords: { $draft: true } }
    vi.mocked(JmapProvider.prototype.messages).mockResolvedValue([remote])
    await service.saveDraft({ ...draft, encryption: 'encrypt', attachments })
    await service.saveDraft({
      ...draft,
      encryption: 'none',
      downgradeConfirmed: true,
      attachments,
      serverId: remote.id,
      serverFingerprint: draftFingerprint(remote),
    })
    await service.lockEncryption()
    await expect(service.deleteDraft(draft.id)).rejects.toThrow('Unlock')
    expect(JmapProvider.prototype.update).not.toHaveBeenCalled()
    expect((await service.drafts())[0].id).toBe(draft.id)
  })
  it('excludes mail contents and login details from diagnostics', async () => {
    await service.saveDraft(draft)
    const log = await service.diagnostics()
    expect(log).not.toContain('recipient@example.com')
    expect(log).not.toContain('disposable')
    expect(log).not.toContain('Hello')
  })
})
describe('undo send', () => {
  type Finished = Extract<AppEvent, { type: 'sendFinished' }>
  let submit: ReturnType<typeof vi.spyOn>
  beforeEach(() => {
    submit = vi
      .spyOn(JmapProvider.prototype, 'submit')
      .mockResolvedValue({ accepted: ['recipient@example.com'], rejected: [] })
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  })
  afterEach(() => {
    vi.useRealTimers()
  })
  const finished = () =>
    vi.waitFor(() => {
      const event = events.find((e): e is Finished => e.type === 'sendFinished')
      expect(event).toBeTruthy()
      return event!
    })
  const restart = async () => {
    service.dispose()
    service = new MailService(new JsonStore(directory), () => {})
    await service.init()
  }

  it('waits out the undo window, then sends the message once', async () => {
    const held = await service.holdSend(draft)
    expect(Date.parse(held.sendAt) - Date.now()).toBeGreaterThan(4500)
    expect((await service.drafts())[0].status).toBe('sending')
    expect(await service.heldSends()).toEqual([held])
    await vi.advanceTimersByTimeAsync(4900)
    expect(submit).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(100)
    expect((await finished()).result?.status).toBe('sent')
    expect(submit).toHaveBeenCalledTimes(1)
    expect(await service.heldSends()).toEqual([])
    expect((await service.drafts())[0].status).toBe('sent')
  })

  it('uses the chosen delay', async () => {
    await service.setSettings({ ...service.settings, undoSendSeconds: 20 })
    const held = await service.holdSend(draft)
    expect(Date.parse(held.sendAt) - Date.now()).toBeGreaterThan(19_500)
    await vi.advanceTimersByTimeAsync(10_000)
    expect(submit).not.toHaveBeenCalled()
  })

  it('undoing leaves nothing on the server and hands the draft back unchanged', async () => {
    await service.holdSend(draft)
    const restored = await service.cancelSend(draft.id)
    expect(restored).toMatchObject({ text: 'Hello', status: 'local' })
    await vi.advanceTimersByTimeAsync(10_000)
    expect(submit).not.toHaveBeenCalled()
    expect(await service.heldSends()).toEqual([])
    expect(await service.submissions()).toEqual([])
    // The draft is editable and sendable again.
    const edited = await service.saveDraft({
      ...draft,
      text: 'Edited',
      updatedAt: '2026-09-23T10:01:00.000Z',
    })
    expect((await service.drafts())[0].text).toBe('Edited')
    expect((await service.send(edited)).status).toBe('sent')
  })

  it('can’t be undone once the message has left', async () => {
    await service.holdSend(draft)
    await vi.advanceTimersByTimeAsync(5000)
    await expect(service.cancelSend(draft.id)).rejects.toThrow('already been sent')
    await finished()
    expect(submit).toHaveBeenCalledTimes(1)
  })

  it('sends at once on request, and only once', async () => {
    await service.holdSend(draft)
    await service.sendNow(draft.id)
    expect((await finished()).result?.status).toBe('sent')
    await vi.advanceTimersByTimeAsync(10_000)
    expect(submit).toHaveBeenCalledTimes(1)
  })

  it('keeps a held message from being changed, deleted or locked away', async () => {
    await service.holdSend(draft)
    await service.saveDraft({ ...draft, text: 'Late autosave', updatedAt: '2026-09-23T11:00:00Z' })
    expect((await service.drafts())[0].text).toBe('Hello')
    await expect(service.deleteDraft(draft.id)).rejects.toThrow()
    await expect(service.lockEncryption()).rejects.toThrow('Wait for drafts and sends')
    await expect(service.holdSend(draft)).rejects.toThrow()
  })

  it('keeps a simultaneous server sync from uploading a held draft or disabling undo', async () => {
    await Promise.all([service.holdSend(draft), service.syncDraft(draft)])
    expect(JmapProvider.prototype.createDraft).not.toHaveBeenCalled()
    await expect(service.deleteDraft(draft.id)).rejects.toThrow()
    await expect(service.cancelSend(draft.id)).resolves.toMatchObject({ text: 'Hello' })
  })

  it('does not remove an account while its message is waiting for undo', async () => {
    await service.holdSend(draft)
    await expect(service.disconnect(account.connectionId)).rejects.toThrow('Wait')
    await expect(service.cancelSend(draft.id)).resolves.toMatchObject({ text: 'Hello' })
    await service.disconnect(account.connectionId)
    expect(service.accounts).toEqual([])
    expect(submit).not.toHaveBeenCalled()
  })

  it('reports a send that fails after the window, keeping the draft', async () => {
    submit.mockRejectedValue(new JmapError('submissionRejected', 'Recipient rejected'))
    await service.holdSend(draft)
    await vi.advanceTimersByTimeAsync(5000)
    const event = await finished()
    expect(event.result).toBeUndefined()
    expect(event.error).toContain('Recipient rejected')
    expect((await service.drafts())[0]).toMatchObject({ text: 'Hello', status: 'error' })
  })

  it('sends held messages when quitting', async () => {
    await service.holdSend(draft)
    expect(service.hasHeldSends()).toBe(true)
    await service.flushHeldSends()
    expect(submit).toHaveBeenCalledTimes(1)
    expect(service.hasHeldSends()).toBe(false)
  })

  it('reports a message interrupted during its window as not sent, and sends nothing', async () => {
    await service.holdSend(draft)
    await restart()
    await vi.advanceTimersByTimeAsync(10_000)
    expect(submit).not.toHaveBeenCalled()
    expect(await service.heldSends()).toEqual([])
    const [saved] = await service.drafts()
    expect(saved).toMatchObject({ text: 'Hello', status: 'local' })
    expect(saved.error).toContain('Nothing was delivered')
    expect(await service.submissions()).toMatchObject([{ draftId: draft.id, state: 'unsent' }])
    // Sending it again is allowed and replaces the notice.
    await service.connect({
      config: { protocol: 'jmap', serverUrl: 'https://mail.example', username: 'test' },
      password: 'disposable',
      name: 'Test',
      remember: false,
      connectionId: 'connection',
    })
    expect((await service.send(saved)).status).toBe('sent')
    expect(await service.submissions()).toEqual([])
  })

  it('dismissing a not-sent notice keeps the draft', async () => {
    await service.holdSend(draft)
    await restart()
    await service.dismissSubmission(draft.id)
    expect(await service.submissions()).toEqual([])
    expect((await service.drafts())[0]).toMatchObject({ text: 'Hello', status: 'local' })
  })
})

describe('untrusted message resource boundaries', () => {
  it('rejects local and reserved IP ranges, including mapped IPv6', async () => {
    for (const address of [
      '127.0.0.1',
      '10.0.0.1',
      '172.16.0.1',
      '192.168.1.1',
      '169.254.169.254',
      '::1',
      '::ffff:127.0.0.1',
      'fc00::1',
      '2001:db8::1',
    ])
      expect(publicAddress(address)).toBe(false)
    expect(publicAddress('8.8.8.8')).toBe(true)
    await expect(publicFetch('http://127.0.0.1/image')).rejects.toThrow('Private network')
  })
})
describe('server request budget', () => {
  /** Waits for the check that connecting started in the background. */
  const settle = () => vi.waitFor(() => expect((service as any).refreshing.size).toBe(0))
  const changes = () => events.filter((e) => e.type === 'changed')
  it('opens plain messages without their source and keeps headers out of the window', async () => {
    const source = vi
      .spyOn(JmapProvider.prototype, 'rawMessage')
      .mockResolvedValue(new TextEncoder().encode('Content-Type: text/plain\r\n\r\nHi'))
    vi.spyOn(JmapProvider.prototype, 'conversation').mockResolvedValue([
      {
        ...mail,
        id: 'plain',
        text: 'Hi',
        plainSource: new TextEncoder().encode('Content-Type: text/plain\r\n\r\n'),
      },
      { ...mail, id: 'unknown', text: 'Hi' },
    ])
    const messages = await service.conversation(account.id, 'thread')
    expect(source.mock.calls.map((call) => call[1])).toEqual(['unknown'])
    expect(messages.map((m) => m.id)).toEqual(['plain', 'unknown'])
    expect(messages.some((m) => 'plainSource' in m)).toBe(false)
  })
  it('reloads the window only for changes it doesn’t show yet', async () => {
    const state = vi.spyOn(JmapProvider.prototype, 'getStateToken').mockReturnValue('s1')
    await settle()
    await service.refreshConnection('connection')
    events = []
    await service.refreshConnection('connection')
    expect(changes()).toEqual([])
    // An unchanged status sends nothing either; each reload of the window costs requests.
    expect(events.filter((e) => e.type === 'accounts')).toEqual([])
    state.mockReturnValue('s2')
    await service.refreshConnection('connection')
    expect(changes()).toEqual([{ type: 'changed', accountId: account.id }])
  })
  it('reloads the window when folder rights change without any mail changing', async () => {
    vi.spyOn(JmapProvider.prototype, 'getStateToken').mockReturnValue('s1')
    await settle()
    await service.refreshConnection('connection')
    events = []
    vi.mocked(JmapProvider.prototype.mailboxes).mockResolvedValue(
      boxes.map((b) =>
        b.id === 'custom' ? { ...b, rights: { ...b.rights, mayDelete: false } } : b,
      ),
    )
    await service.refreshConnection('connection')
    expect(changes()).toEqual([{ type: 'changed', accountId: account.id }])
  })
  it('skips the echo of the user’s own change but still checks for new mail', async () => {
    vi.spyOn(JmapProvider.prototype, 'getStateToken').mockReturnValue('s1')
    const listener = vi.mocked(JmapProvider.prototype.subscribe).mock.calls[0][0]
    await settle()
    await service.mutate({
      targets: [{ accountId: account.id, threadId: 'thread' }],
      action: 'read',
    })
    events = []
    const checks = vi.mocked(JmapProvider.prototype.mailboxes).mock.calls.length
    listener({ type: 'changed', accountId: account.id, emailState: 's1' })
    await settle()
    expect(changes()).toEqual([])
    expect(vi.mocked(JmapProvider.prototype.mailboxes).mock.calls.length).toBeGreaterThan(checks)
    listener({ type: 'changed', accountId: account.id, emailState: 's2' })
    expect(changes()).toEqual([{ type: 'changed', accountId: account.id }])
  })
  it('checks again once when mail changes during a check', async () => {
    await settle()
    let release!: () => void
    vi.mocked(JmapProvider.prototype.mailboxes).mockImplementationOnce(
      () => new Promise((resolve) => (release = () => resolve(boxes))),
    )
    const first = service.refreshConnection('connection')
    await vi.waitFor(() => expect(release).toBeDefined())
    const checks = vi.mocked(JmapProvider.prototype.query).mock.calls.length
    void service.refreshConnection('connection')
    void service.refreshConnection('connection')
    release()
    await first
    expect(vi.mocked(JmapProvider.prototype.query).mock.calls.length - checks).toBe(2)
  })
  it('ignores a late unread count from a removed account', async () => {
    await settle()
    let finish!: (boxes: Mailbox[]) => void
    vi.mocked(JmapProvider.prototype.mailboxes).mockImplementationOnce(
      () => new Promise((resolve) => (finish = resolve)),
    )
    const check = service.refreshConnection(account.connectionId)
    await service.disconnect(account.connectionId)
    events = []
    finish([{ ...boxes[0], unreadEmails: 17 }])
    await check
    expect(events).toEqual([])
  })
  it('treats a pause the server asked for as a pause, not an outage', async () => {
    await settle()
    vi.mocked(JmapProvider.prototype.mailboxes).mockRejectedValue(
      new JmapError('rateLimit', 'The mail server asked inlark to pause.', 30),
    )
    await service.refreshConnection('connection')
    expect((service as any).accounts[0].status).toBe('connected')
    vi.mocked(JmapProvider.prototype.query).mockRejectedValue(
      new JmapError('rateLimit', 'The mail server asked inlark to pause.', 30),
    )
    await expect(service.query({ view: 'inbox' })).rejects.toThrow()
    expect((service as any).accounts[0].status).toBe('connected')
  })
})
