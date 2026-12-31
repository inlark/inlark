import { publicFetch } from '../apps/desktop/src/main/public-fetch'
import { lookup } from 'node:dns/promises'
import { dialog } from 'electron'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { mkdtemp, readFile, writeFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { randomUUID } from 'node:crypto'
import { CryptoEngine, Vault } from '../packages/crypto/src'
import { identityKey, type Draft, type Identity, type Message } from '../packages/core/src'
import { JsonStore } from '../apps/desktop/src/main/storage'
import { EncryptionService, type CryptoTransport } from '../apps/desktop/src/main/encryption'
import { MailService } from '../apps/desktop/src/main/service'
import { ImapProvider } from '../packages/imap/src'
import { openInProcessIndex } from '../apps/desktop/src/main/imap-index/sqlite-index'
import { FakeImapServer } from './support/fake-imap'
import { parseMime } from '../packages/mime/src'
import {
  armoredPayload,
  encryptedMime,
  splitEntity,
  header,
  autocryptHeader,
} from '../packages/crypto/src'
vi.mock('electron', () => ({
  app: { getVersion: () => 'test' },
  safeStorage: {
    isEncryptionAvailable: () => false,
    getSelectedStorageBackend: () => 'basic_text',
  },
  dialog: { showOpenDialog: vi.fn(), showSaveDialog: vi.fn() },
  shell: {},
  Notification: { isSupported: () => false },
}))
vi.mock('../apps/desktop/src/main/public-fetch', () => ({
  publicFetch: vi.fn(async () => ({ status: 404, type: '', bytes: Buffer.alloc(0) })),
}))
vi.mock('node:dns/promises', () => ({
  lookup: vi.fn(async () => [{ address: '1.1.1.1', family: 4 }]),
}))
const file = (name: string) => readFile(new URL('./fixtures/openpgp/' + name, import.meta.url))
let directory: string, store: JsonStore, service: EncryptionService, engine: CryptoEngine
const own: Identity = {
  id: 'default',
  accountId: JSON.stringify(['crypto-test', 'imap']),
  name: 'Bob',
  email: 'bob@encryption.test',
}
const message: Message = {
  id: 'fixture',
  accountId: own.accountId,
  threadId: 'thread',
  subject: 'Visible fixture subject',
  from: [{ name: 'Alice', email: 'alice@encryption.test' }],
  to: [{ name: 'Bob', email: own.email }],
  cc: [],
  bcc: [],
  replyTo: [],
  receivedAt: '2026-10-07T12:00:00.000Z',
  sentAt: '2026-10-07T10:00:00.000Z',
  preview: '',
  size: 1,
  hasAttachment: true,
  keywords: { $seen: true },
  mailboxIds: { inbox: true },
}
const draft = (): Draft => ({
  id: randomUUID(),
  accountId: own.accountId,
  identityId: own.id,
  to: [{ name: 'Alice', email: 'alice@encryption.test' }],
  cc: [],
  bcc: [{ name: 'Carol', email: 'carol@encryption.test' }],
  subject: 'VISIBLE',
  text: 'PRIVATE BODY MARKER',
  html: '<p>PRIVATE BODY MARKER</p>',
  attachments: [],
  updatedAt: new Date().toISOString(),
  status: 'local',
  encryption: 'encrypt',
})
const factory = (): CryptoTransport =>
  ({
    call: async (method, ...args) => (engine[method] as Function).apply(engine, args),
    close: async () => {
      engine.lock()
    },
  }) as CryptoTransport
async function seed() {
  const privateRecord = await engine.importPrivate(
    (await file('bob-private.asc')).toString(),
    own.email,
  )
  const vault = new Vault(join(directory, 'encryption-vault.json'))
  await vault.init()
  await vault.create('vault-password')
  await vault.putJSON('private:' + privateRecord.fingerprint, privateRecord)
  await vault.lock()
  const keys = [] as any[]
  for (const name of ['alice', 'bob', 'carol']) {
    const email = name + '@encryption.test',
      [info] = await engine.inspect((await file(name + '-public.asc')).toString(), email)
    keys.push({
      ...info,
      email,
      binary: Buffer.from(info.binary).toString('base64'),
      sources: [name === 'bob' ? 'own' : 'autocrypt'],
      confirmed: name === 'bob',
      accepted: true,
      backup: name === 'bob' ? 'needed' : undefined,
    })
  }
  await store.write('encryption-state', {
    identities: {
      [identityKey(own.accountId, own.id)]: {
        accountId: own.accountId,
        identityId: own.id,
        email: own.email,
        fingerprint: privateRecord.fingerprint,
        enabled: true,
        prefer: false,
      },
    },
    keys,
    accepted: Object.fromEntries(keys.map((k) => [k.email, k.fingerprint])),
    peers: {},
    refreshed: {},
  })
}
beforeEach(async () => {
  vi.mocked(dialog.showOpenDialog).mockReset()
  vi.mocked(dialog.showSaveDialog).mockReset()
  vi.mocked(publicFetch)
    .mockReset()
    .mockResolvedValue({ status: 404, type: '', bytes: Buffer.alloc(0) })
  vi.mocked(lookup)
    .mockReset()
    .mockResolvedValue([{ address: '1.1.1.1', family: 4 }] as any)
  directory = await mkdtemp(join(tmpdir(), 'inlark-encryption-'))
  store = new JsonStore(directory)
  await store.init()
  engine = new CryptoEngine()
  await seed()
  service = new EncryptionService(store, factory)
  await service.init()
  await service.unlock('vault-password')
})
afterEach(async () => {
  await service.lock()
  await rm(directory, { recursive: true, force: true })
  vi.clearAllMocks()
})

it('separates encryption, signature validity and confirmed sender identity, including inline and unsigned mail', async () => {
  for (const name of [
    'encrypted-signed.eml',
    'encrypted-unsigned.eml',
    'signed.eml',
    'invalid-signature.eml',
    'inline-encrypted.eml',
    'inline-signed.eml',
  ]) {
    const result = await service.read(message, await file(name))
    expect(['decrypted', 'signed']).toContain(result.security?.state)
    expect(result.text).toContain('fixture')
    expect(result.security?.confirmed).toBe(false)
    if (name === 'invalid-signature.eml') expect(result.security?.signature).toBe('invalid')
    if (name === 'encrypted-unsigned.eml') expect(result.security?.signature).toBe('unsigned')
    if (name === 'encrypted-signed.eml') expect(result.security?.signature).toBe('valid')
  }
  const status = await service.status(),
    key = status.keys.find((k) => k.email === 'alice@encryption.test')!
  await service.accept(key.email, key.fingerprint, true)
  expect(
    (await service.read(message, await file('encrypted-signed.eml'))).security?.confirmed,
  ).toBe(true)
  const inline = splitEntity(await file('inline-encrypted.eml'))
  const encoded = Buffer.from(
    'Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n' +
      inline.body.toString('base64') +
      '\r\n',
  )
  expect((await service.read(message, encoded)).text).toContain('Secret inline fixture body.')
  const state: any = await store.read('encryption-state', {})
  state.keys = state.keys.filter((key: any) => key.email !== 'alice@encryption.test')
  await store.write('encryption-state', state)
  const withoutSigner = new EncryptionService(store, factory)
  await withoutSigner.init()
  await withoutSigner.unlock('vault-password')
  const unverified = await withoutSigner.read(message, await file('encrypted-signed.eml'))
  expect(unverified.security).toMatchObject({
    state: 'decrypted',
    signature: 'unknown',
    confirmed: false,
  })
  expect(unverified.text).toContain('fixture')
  await withoutSigner.lock()
})
it('allows attachments from signed, unencrypted mail without unlocking a vault, only in the owning account', async () => {
  const main = new MailService(store, () => {}, { crypto: factory })
  await main.init()
  try {
    expect(main.encryption.vault.unlocked).toBe(false)
    const signed = await main.encryption.read(message, await file('signed.eml'))
    const [attachment] = signed.attachments!
    const path = join(directory, 'saved.txt')
    vi.mocked(dialog.showSaveDialog).mockResolvedValueOnce({ canceled: false, filePath: path })
    await main.attachment(message.accountId, attachment, false)
    expect(await readFile(path, 'utf8')).toBe('Secret fixture attachment.')
    await expect(main.stageRemoteAttachments('different-account', [attachment])).rejects.toThrow()
    await main.unlockEncryption('vault-password')
    const encrypted = await main.encryption.read(message, await file('encrypted-signed.eml'))
    await main.lockEncryption()
    await expect(
      main.stageRemoteAttachments(message.accountId, encrypted.attachments!),
    ).rejects.toThrow()
  } finally {
    main.dispose()
  }
})
it('retains a single attachment per open revision and revokes its handle when the account is cleared', async () => {
  const raw = await file('encrypted-signed.eml')
  const first = await service.read(message, raw)
  const id = first.attachments![0].blobId
  const again = await service.read(message, raw)
  expect(again.attachments![0].blobId).toBe(id)
  expect(service.attachments.size).toBe(1)
  const other = await service.read({ ...message, accountId: 'other' }, raw)
  expect(other.attachments![0].blobId).not.toBe(id)
  const bytes = service.attachments.get(id)!.content
  service.clearAttachments(message.accountId)
  expect(bytes.every((byte) => byte === 0)).toBe(true)
  expect([...service.attachments.keys()]).toEqual([other.attachments![0].blobId])
  const reopened = await service.read(message, raw)
  expect(reopened.attachments![0].blobId).not.toBe(id)
})
it('locks decrypted attachments and views, and never exposes content on locked or missing-key reads', async () => {
  const read = await service.read(message, await file('encrypted-signed.eml'))
  expect(service.attachments.size).toBeGreaterThan(0)
  const attachment = service.attachments.get(read.attachments![0].blobId)!.content
  await service.lock()
  expect(service.attachments.size).toBe(0)
  expect(attachment.every((byte) => byte === 0)).toBe(true)
  const locked = await service.read(message, await file('encrypted-signed.eml'))
  expect(locked.security?.state).toBe('locked')
  expect(locked.text).toBe('')
  expect(locked.attachments).toEqual([])
})
it('blocks corrupted ciphertext and missing-key reads before releasing bodies or attachment handles', async () => {
  const armor = armoredPayload(await file('encrypted-unsigned.eml')),
    line = armor
      .split(/\r?\n/)
      .filter((value) => /^[A-Za-z0-9+/]{4,}={0,2}$/.test(value))
      .at(-1)!,
    corrupt = armor.replace(line, (line[0] === 'A' ? 'B' : 'A') + line.slice(1))
  const blocked = await service.read(message, encryptedMime(corrupt))
  expect(blocked.security?.state).toBe('integrityFailure')
  expect(blocked.text).toBe('')
  expect(blocked.attachments).toEqual([])
  expect(service.attachments.size).toBe(0)
  await engine.load([
    await engine.importPrivate(
      (await file('alice-private.asc')).toString(),
      'alice@encryption.test',
    ),
  ])
  const missing = await service.read(message, await file('inline-encrypted.eml'))
  expect(missing.security?.state).toBe('missingKey')
  expect(missing.text).toBe('')
  expect(service.attachments.size).toBe(0)
})
it('allows explicit ordinary mail with an unusable sender key while blocking protected sends', async () => {
  const state: any = await store.read('encryption-state', {}),
    key = state.keys.find((k: any) => k.email === own.email)
  key.publicKey = await engine.revoke(key.fingerprint)
  await store.write('encryption-state', state)
  const changed = new EncryptionService(store, factory)
  await changed.init()
  await changed.unlock('vault-password')
  await expect(changed.compose(draft(), own, 'blocked@encryption.test', [])).rejects.toThrow(
    'sender’s key',
  )
  const ordinary = await changed.compose(
    { ...draft(), encryption: 'none', downgradeConfirmed: true },
    own,
    'ordinary@encryption.test',
    [],
  )
  expect((await parseMime(ordinary)).text).toContain('PRIVATE BODY MARKER')
  expect(header(splitEntity(ordinary), 'autocrypt')).toBe('')
  await changed.lock()
})
it('encrypts Bcc content to all recipients and sender, omits Bcc headers and gossip, and encrypts drafts only to self', async () => {
  const input = draft(),
    mime = await service.compose(input, own, 'message@encryption.test', [
      {
        name: 'private.txt',
        type: 'text/plain',
        content: Buffer.from('PRIVATE ATTACHMENT MARKER'),
      },
    ])
  expect(mime.toString()).not.toContain('MARKER')
  expect(mime.toString()).not.toContain('carol@encryption.test')
  expect(header(splitEntity(mime), 'bcc')).toBe('')
  const record = await engine.importPrivate(
    (await file('alice-private.asc')).toString(),
    'alice@encryption.test',
  )
  await engine.load([record])
  const decrypted = await engine.decrypt(
    armoredPayload(mime),
    (await service.status()).keys.map((k) => k.publicKey),
  )
  expect(Buffer.from(decrypted.data).toString()).not.toContain('addr=carol@encryption.test')
  expect((await parseMime(decrypted.data)).text).toContain('PRIVATE BODY MARKER')
  await engine.load([
    await engine.importPrivate((await file('bob-private.asc')).toString(), own.email),
  ])
  const self = await service.compose(input, own, 'draft@encryption.test', [], true)
  expect(header(splitEntity(self), 'autocrypt-draft-state')).toContain('encrypt=yes')
  await engine.load([record])
  await expect(engine.decrypt(armoredPayload(self), [record.publicKey])).rejects.toThrow()
})
it('blocks changed, conflicting and unusable recipient keys without downgrading', async () => {
  const state: any = await store.read('encryption-state', {})
  const replacement = await engine.generate('Alice replacement', 'alice@encryption.test'),
    [info] = await engine.inspect(replacement.publicKey, 'alice@encryption.test')
  state.keys.push({
    ...info,
    email: 'alice@encryption.test',
    binary: Buffer.from(info.binary).toString('base64'),
    sources: ['wkd'],
    confirmed: false,
    accepted: false,
  })
  await store.write('encryption-state', state)
  const changed = new EncryptionService(store, factory)
  await changed.init()
  await changed.unlock('vault-password')
  const ready = await changed.readiness(own.accountId, own.id, ['alice@encryption.test'])
  expect(ready.recipients[0].status).toBe('changed')
  expect(ready.recommend).toBe(false)
  await expect(changed.compose(draft(), own, 'blocked@encryption.test', [])).rejects.toThrow(
    'alice@encryption.test (changed)',
  )
  await changed.accept('alice@encryption.test', info.fingerprint, false)
  expect(
    (await changed.readiness(own.accountId, own.id, ['alice@encryption.test'])).recipients[0]
      .status,
  ).toBe('ready')
  await changed.lock()
})
it('imports an explicitly chosen replacement while retaining, decrypting and backing up the original private key', async () => {
  const old = (await service.status()).identities[0].fingerprint,
    replacement = await engine.generate('Bob replacement', own.email),
    input = join(directory, 'replacement.asc')
  await writeFile(input, replacement.privateKey)
  vi.mocked(dialog.showOpenDialog).mockResolvedValueOnce({ canceled: false, filePaths: [input] })
  const status = await service.setup(own, 'replace', undefined, undefined, true)
  expect(status.identities[0].fingerprint).toBe(replacement.fingerprint)
  expect(status.keys.find((k) => k.fingerprint === old)).toMatchObject({
    retired: true,
    accepted: false,
  })
  expect(status.keys.find((k) => k.fingerprint === replacement.fingerprint)).toMatchObject({
    retired: false,
    accepted: true,
  })
  expect(service.vault.ids('private:')).toContain('private:' + old)
  expect((await service.read(message, await file('encrypted-signed.eml'))).text).toContain(
    'Secret fixture body.',
  )
  const path = join(directory, 'retired-backup.asc')
  vi.mocked(dialog.showSaveDialog).mockResolvedValueOnce({ canceled: false, filePath: path })
  await service.exportKey(old, 'backup', 'separate-backup-password')
  expect(
    (
      await engine.importPrivate(
        await readFile(path, 'utf8'),
        own.email,
        'separate-backup-password',
        true,
      )
    ).fingerprint,
  ).toBe(old)
  expect(JSON.stringify(await service.status())).not.toContain('PGP PRIVATE KEY')
})
it('keeps protected main-process drafts and attachments encrypted through crash recovery, lock and tombstones', async () => {
  const server = new FakeImapServer(),
    submit = vi.fn(async () => ({
      accepted: ['alice@encryption.test', 'carol@encryption.test'],
      rejected: [],
    }))
  const main = new MailService(store, () => {}, {
    crypto: factory,
    providers: (options) =>
      new ImapProvider({
        connectionId: options.connectionId,
        name: options.name,
        config: options.config as any,
        password: options.secrets.password,
        index: openInProcessIndex(':memory:'),
        readAttachment: options.readAttachment,
        background: false,
        ports: server.port,
        smtp: { submit, verify: async () => {} },
        timing: { sentCopyGraceMs: 0, previews: 0 },
      }),
  })
  await main.init()
  await main.connect({
    connectionId: 'crypto-test',
    name: 'Encrypted',
    password: 'disposable',
    remember: false,
    config: {
      protocol: 'imap',
      email: own.email,
      incoming: { host: 'imap.encryption.test', port: 993, security: 'tls', username: 'bob' },
      outgoing: { host: 'smtp.encryption.test', port: 587, security: 'starttls', username: 'bob' },
      outgoingSameCredentials: true,
    },
  })
  await main.unlockEncryption('vault-password')
  const input = draft()
  const original = join(directory, 'selected-private.txt')
  await writeFile(original, 'PRIVATE ATTACHMENT MARKER')
  vi.mocked(dialog.showOpenDialog).mockResolvedValueOnce({ canceled: false, filePaths: [original] })
  input.attachments = await main.stageAttachments(true)
  expect(await readFile(join(directory, 'staging.json'), 'utf8')).not.toContain(
    'selected-private.txt',
  )
  expect(main.encryption.vault.ids('attachment:')).toContain(
    'attachment:' + input.attachments[0].id,
  )
  await expect(
    readFile(join(directory, 'attachments', input.attachments[0].id)),
  ).rejects.toMatchObject({ code: 'ENOENT' })
  // A first autosave can finish just before encryption is enabled in the composer.
  const plaintext = await main.syncDraft({ ...input, encryption: undefined })
  expect(plaintext.status).toBe('synced')
  await main.saveDraft(input)
  expect(await readFile(join(directory, 'drafts.json'), 'utf8')).not.toContain('MARKER')
  expect(await readFile(join(directory, 'encryption-vault.json'), 'utf8')).not.toContain('MARKER')
  await main.lockEncryption()
  expect((await main.drafts())[0].text).toBe('')
  await main.unlockEncryption('vault-password')
  expect((await main.drafts())[0].text).toBe('PRIVATE BODY MARKER')
  await expect(main.saveDraft({ ...input, encryption: 'none' })).rejects.toThrow('Confirm')
  const saved = await main.syncDraft(input)
  expect(saved.status).toBe('synced')
  expect(saved.earlierPlaintext).toBe(true)
  expect(saved.serverFingerprint).toMatch(/^[a-f0-9]{64}$/)
  expect(server.box('Drafts').messages).toHaveLength(1)
  expect(saved.serverId).not.toBe(plaintext.serverId)
  // A delayed edit still carries the plaintext revision we have already removed.
  const edited = await main.syncDraft({
    ...saved,
    serverId: plaintext.serverId,
    serverFingerprint: plaintext.serverFingerprint,
    text: 'PRIVATE BODY MARKER edited',
    html: '<p>PRIVATE BODY MARKER edited</p>',
    updatedAt: new Date(Date.parse(saved.updatedAt) + 1000).toISOString(),
  })
  expect(edited.status).toBe('synced')
  expect(edited.serverId).not.toBe(saved.serverId)
  expect(edited.serverFingerprint).not.toBe(saved.serverFingerprint)
  expect(server.box('Drafts').messages).toHaveLength(1)
  expect(await readFile(join(directory, 'drafts.json'), 'utf8')).not.toContain('MARKER')
  const sent = await main.send(edited)
  expect(sent.status).toBe('sent')
  expect(Buffer.from(submit.mock.calls[0][2]).toString()).not.toContain('MARKER')
  const tombstone = (await main.drafts()).find((d) => d.id === input.id)!
  expect(tombstone.status).toBe('sent')
  expect(tombstone.text).toBe('')
  expect(main.encryption.vault.ids('draft:')).not.toContain('draft:' + input.id)
  expect(main.encryption.vault.ids('attachment:')).not.toContain(
    'attachment:' + input.attachments[0].id,
  )
  const partial = draft()
  submit.mockImplementationOnce(
    async () =>
      ({
        accepted: ['alice@encryption.test'],
        rejected: [{ email: 'carol@encryption.test', reason: '550 Refused' }],
      }) as any,
  )
  expect((await main.send(partial)).status).toBe('partial')
  await main.lockEncryption()
  await expect(main.recoverRejected(partial.id)).rejects.toThrow('Unlock')
  await main.unlockEncryption('vault-password')
  const recovered = await main.recoverRejected(partial.id)
  expect(recovered.text).toBe('PRIVATE BODY MARKER')
  expect([...recovered.to, ...recovered.cc, ...recovered.bcc].map((a) => a.email)).toEqual([
    'carol@encryption.test',
  ])
  expect(main.encryption.vault.ids('draft:')).toContain('draft:' + recovered.id)
  expect(await readFile(join(directory, 'drafts.json'), 'utf8')).not.toContain('MARKER')
  await main.lockEncryption()
  await main.unlockEncryption('vault-password')
  expect((await main.drafts()).find((d) => d.id === recovered.id)?.text).toBe('PRIVATE BODY MARKER')
  const uncertain = draft()
  submit.mockRejectedValueOnce(new Error('Lost final response'))
  expect((await main.send(uncertain)).status).toBe('uncertain')
  await main.lockEncryption()
  await expect(main.replaceUncertain(uncertain.id)).rejects.toThrow('Unlock')
  await main.unlockEncryption('vault-password')
  const replacement = await main.replaceUncertain(uncertain.id)
  await main.lockEncryption()
  await main.unlockEncryption('vault-password')
  expect((await main.drafts()).find((d) => d.id === replacement.id)?.text).toBe(
    'PRIVATE BODY MARKER',
  )
  expect(main.encryption.vault.ids('draft:')).toContain('draft:' + uncertain.id)
  const downgrade = draft()
  await main.saveDraft(downgrade)
  await main.saveDraft({
    ...downgrade,
    encryption: 'none',
    downgradeConfirmed: true,
    text: 'Explicitly ordinary revised content',
    updatedAt: new Date(Date.now() + 1000).toISOString(),
  })
  expect(main.encryption.vault.ids('draft:')).not.toContain('draft:' + downgrade.id)
  await main.lockEncryption()
  await main.unlockEncryption('vault-password')
  expect((await main.drafts()).find((d) => d.id === downgrade.id)?.text).toBe(
    'Explicitly ordinary revised content',
  )
  main.dispose()
  await new Promise((resolve) => setTimeout(resolve, 30))
})

it('uses advanced WKD first, falls back to direct only for absent DNS, and keeps the same fingerprint accepted', async () => {
  const [info] = await engine.inspect(
    (await file('alice-public.asc')).toString(),
    'alice@encryption.test',
  )
  vi.mocked(publicFetch).mockResolvedValue({
    status: 200,
    type: 'application/octet-stream',
    bytes: Buffer.from(info.binary),
  })
  const initial = (await service.status()).keys.find((k) => k.email === 'alice@encryption.test')!
  await service.discover(initial.email, true)
  expect(vi.mocked(publicFetch).mock.calls[0][0]).toContain('https://openpgpkey.encryption.test/')
  expect((await service.status()).keys.find((k) => k.email === initial.email)?.accepted).toBe(true)
  expect(
    (await service.readiness(own.accountId, own.id, [initial.email])).recipients[0].status,
  ).toBe('ready')
  vi.mocked(publicFetch).mockClear()
  vi.mocked(lookup).mockRejectedValueOnce(
    Object.assign(new Error('Absent DNS'), { code: 'ENOTFOUND' }),
  )
  await service.discover(initial.email, true)
  expect(vi.mocked(publicFetch).mock.calls[0][0]).toContain(
    'https://encryption.test/.well-known/openpgpkey/hu/',
  )
  vi.mocked(publicFetch).mockClear().mockRejectedValueOnce(new Error('TLS failed'))
  await service.discover(initial.email, true)
  expect(vi.mocked(publicFetch).mock.calls).toHaveLength(1)
  expect(vi.mocked(publicFetch).mock.calls[0][0]).toContain('https://openpgpkey.')
})
it('discovers keys and preference from bounded unopened-message headers after WKD and refreshes stale peer state', async () => {
  const dave = await engine.generate('Dave', 'dave@encryption.test'),
    advertisement = autocryptHeader(
      'dave@encryption.test',
      await engine.autocryptKey(dave.publicKey, 'dave@encryption.test'),
      true,
    ),
    oldDate = new Date(Date.now() - 40 * 86400_000).toISOString(),
    recentDate = new Date().toISOString(),
    hintMessage = {
      ...message,
      from: [{ name: 'Dave', email: 'dave@encryption.test' }],
      sentAt: oldDate,
      receivedAt: oldDate,
    },
    hints = vi.fn(async () => [
      { message: hintMessage, headers: Buffer.from(advertisement + '\r\n\r\n') },
    ]),
    automatic = new EncryptionService(store, factory, hints)
  await automatic.init()
  await automatic.unlock('vault-password')
  await automatic.preference(own.accountId, own.id, true, true)
  const ready = await automatic.readiness(own.accountId, own.id, ['dave@encryption.test'])
  expect(vi.mocked(publicFetch)).toHaveBeenCalled()
  expect(ready).toMatchObject({
    recommend: true,
    recipients: [{ status: 'ready', confirmed: false, prefers: true }],
  })
  await automatic.readiness(own.accountId, own.id, ['dave@encryption.test'])
  expect(hints).toHaveBeenCalledTimes(1)
  hints.mockResolvedValueOnce([
    {
      message: { ...hintMessage, receivedAt: recentDate, sentAt: recentDate },
      headers: Buffer.from('Content-Type: text/plain\r\n\r\n'),
    },
  ])
  await automatic.discover('dave@encryption.test', true)
  expect(
    (await automatic.readiness(own.accountId, own.id, ['dave@encryption.test'])).recommend,
  ).toBe(false)
  await automatic.preference(own.accountId, own.id, false, false)
  vi.mocked(publicFetch).mockClear()
  await automatic.readiness(own.accountId, own.id, ['new@encryption.test'])
  expect(vi.mocked(publicFetch)).not.toHaveBeenCalled()
  expect(hints).toHaveBeenCalledTimes(2)
  await automatic.lock()
})
it('rejects wrong-address WKD keys and stale or malformed Autocrypt headers without replacing accepted keys', async () => {
  const [info] = await engine.inspect((await file('alice-public.asc')).toString())
  vi.mocked(publicFetch).mockResolvedValueOnce({
    status: 200,
    type: '',
    bytes: Buffer.from(info.binary),
  })
  await expect(service.discover('wrong@encryption.test', true)).rejects.toThrow('match')
  const replacement = await engine.generate('Alice replacement', 'alice@encryption.test'),
    [replacementInfo] = await engine.inspect(replacement.publicKey)
  const raw = await file('unsigned.eml'),
    header = Buffer.from(
      'Autocrypt: addr=alice@encryption.test; prefer-encrypt=mutual; keydata=' +
        Buffer.from(info.binary).toString('base64') +
        '\r\n',
    )
  await service.observe(message, Buffer.concat([header, raw]))
  const old = Buffer.from(
    'Autocrypt: addr=alice@encryption.test; keydata=' +
      Buffer.from(replacementInfo.binary).toString('base64') +
      '\r\n',
  )
  await service.observe({ ...message, sentAt: '2026-10-06T10:00:00Z' }, Buffer.concat([old, raw]))
  const keys = (await service.status()).keys.filter((k) => k.email === 'alice@encryption.test')
  expect(keys).toHaveLength(1)
  expect(keys[0].fingerprint).toBe(info.fingerprint)
  await service.preference(own.accountId, own.id, true, true)
  expect(
    (await service.readiness(own.accountId, own.id, ['alice@encryption.test'])).recommend,
  ).toBe(true)
  await service.observe(
    { ...message, receivedAt: '2026-12-07T12:00:00Z', sentAt: '2026-12-07T10:00:00Z' },
    raw,
  )
  expect(
    (await service.readiness(own.accountId, own.id, ['alice@encryption.test'])).recommend,
  ).toBe(false)
})
it('uses a contact key added from a file or text once chosen, and forgets it when removed', async () => {
  const email = 'dave@encryption.test',
    dave = await engine.generate('Dave', email),
    data = 'Our key:\n' + dave.publicKey.replace(/^/gm, '  ') + '\nThanks'
  const status = async () => (await service.readiness(own.accountId, own.id, [email])).recipients[0]
  expect((await status()).status).toBe('missing')
  // Reading a key only shows it.
  expect(await service.readKeys('Dave@Encryption.test', data)).toEqual([
    expect.objectContaining({ fingerprint: dave.fingerprint, name: 'Dave', usable: true }),
  ])
  expect((await status()).status).toBe('missing')
  await service.addKey('Dave@Encryption.test', data, dave.fingerprint, false)
  expect(await status()).toMatchObject({ status: 'ready', confirmed: false })
  const message = { ...draft(), to: [{ name: 'Dave', email }], bcc: [] },
    raw = await service.compose(message, own, 'manual@encryption.test', [])
  const recipient = new CryptoEngine()
  await recipient.load([dave])
  const opened = await recipient.decrypt(armoredPayload(raw), [])
  expect(Buffer.from(opened.data).toString()).toContain('PRIVATE BODY MARKER')
  // The choice survives a restart.
  const restarted = new EncryptionService(store, factory)
  await restarted.init()
  expect((await restarted.status()).keys.find((k) => k.email === email)).toMatchObject({
    sources: ['manual'],
    accepted: true,
  })
  // Adding it again, as a binary file this time, keeps it verified.
  const [info] = await engine.inspect(dave.publicKey, email)
  await service.addKey(email, data, dave.fingerprint, true)
  await service.addKey(email, info.binary, dave.fingerprint, false)
  expect(await status()).toMatchObject({ status: 'ready', confirmed: true })
  await service.removeKey(email, dave.fingerprint)
  expect((await status()).status).toBe('missing')
  expect((await service.status()).keys.some((k) => k.email === email)).toBe(false)
})
it('replaces a found key with an added one and offers the found key again after removal', async () => {
  const email = 'alice@encryption.test',
    found = (await service.status()).keys.find((k) => k.email === email)!,
    replacement = await engine.generate('Alice', email)
  await service.addKey(email, replacement.publicKey, replacement.fingerprint, false)
  const status = async () => (await service.readiness(own.accountId, own.id, [email])).recipients[0]
  expect(await status()).toMatchObject({ status: 'ready', fingerprint: replacement.fingerprint })
  await expect(service.removeKey(email, found.fingerprint)).rejects.toThrow('Only keys you added')
  await service.removeKey(email, replacement.fingerprint)
  expect(await status()).toMatchObject({ status: 'changed', fingerprint: undefined })
  await service.accept(email, found.fingerprint, false)
  expect(await status()).toMatchObject({ status: 'ready', fingerprint: found.fingerprint })
})
it('never encrypts to an unreviewed key after the accepted one was removed', async () => {
  const email = 'dave@encryption.test',
    added = await engine.generate('Dave', email),
    other = await engine.generate('Dave', email),
    [info] = await engine.inspect(other.publicKey, email),
    publish = () =>
      vi.mocked(publicFetch).mockResolvedValueOnce({
        status: 200,
        type: '',
        bytes: Buffer.from(info.binary),
      })
  const status = async (from = service) =>
    (await from.readiness(own.accountId, own.id, [email])).recipients[0].status
  const send = () =>
    service.compose(
      { ...draft(), to: [{ name: 'Dave', email }], bcc: [] },
      own,
      'removed@encryption.test',
      [],
    )
  await service.addKey(email, added.publicKey, added.fingerprint, true)
  publish()
  await service.discover(email, true)
  expect(await status()).toBe('changed')
  await service.removeKey(email, added.fingerprint)
  expect(await status()).toBe('changed')
  await expect(send()).rejects.toThrow('dave@encryption.test (changed)')
  // The decision still stands after a restart.
  const restarted = new EncryptionService(store, factory)
  await restarted.init()
  await restarted.unlock('vault-password')
  expect(await status(restarted)).toBe('changed')
  await service.accept(email, other.fingerprint, false)
  expect(await status()).toBe('ready')
  await expect(send()).resolves.toBeDefined()
})
it('keeps a key chosen while recipients are being checked, and encrypts only to it', async () => {
  const email = 'dave@encryption.test',
    first = await engine.generate('Dave', email),
    chosen = await engine.generate('Dave', email),
    [info] = await engine.inspect(first.publicKey, email)
  // Pauses the next inspection of the first key until released.
  let hold: { reached: () => void; released: Promise<void> } | undefined
  const pausing = (): CryptoTransport => {
    const transport = factory()
    return {
      ...transport,
      call: (async (method: string, ...args: unknown[]) => {
        const result = await (transport.call as Function)(method, ...args)
        if (hold && method === 'inspect' && args[0] === info.publicKey) {
          const { reached, released } = hold
          hold = undefined
          reached()
          await released
        }
        return result
      }) as CryptoTransport['call'],
    }
  }
  const pause = () => {
    let release = () => {}
    const reached = new Promise<void>((resolve) => {
      hold = { reached: resolve, released: new Promise((done) => (release = done)) }
    })
    return { reached, release: () => release() }
  }
  const racing = new EncryptionService(store, pausing)
  await racing.init()
  await racing.unlock('vault-password')
  vi.mocked(publicFetch).mockResolvedValueOnce({
    status: 200,
    type: '',
    bytes: Buffer.from(info.binary),
  })
  await racing.discover(email, true)
  const { reached, release } = pause()
  const sending = racing.compose(
    { ...draft(), to: [{ name: 'Dave', email }], bcc: [] },
    own,
    'racing@encryption.test',
    [],
  )
  await reached
  await racing.addKey(email, chosen.publicKey, chosen.fingerprint, true)
  release()
  const message = armoredPayload(await sending),
    keys = (await racing.status()).keys.filter((k) => k.email === email)
  expect(keys.filter((k) => k.accepted).map((k) => k.fingerprint)).toEqual([chosen.fingerprint])
  const recipient = new CryptoEngine()
  await recipient.load([chosen])
  expect(Buffer.from((await recipient.decrypt(message, [])).data).toString()).toContain(
    'PRIVATE BODY MARKER',
  )
  await recipient.load([first])
  await expect(recipient.decrypt(message, [])).rejects.toThrow()
  await racing.lock()
})
it('blocks a send when a recipient’s key changes after it was checked', async () => {
  const email = 'dave@encryption.test',
    first = await engine.generate('Dave', email),
    chosen = await engine.generate('Dave', email)
  await service.addKey(email, first.publicKey, first.fingerprint, true)
  const check = service.readiness.bind(service)
  vi.spyOn(service, 'readiness').mockImplementationOnce(async (...args) => {
    const ready = await check(...args)
    await service.addKey(email, chosen.publicKey, chosen.fingerprint, true)
    return ready
  })
  await expect(
    service.compose(
      { ...draft(), to: [{ name: 'Dave', email }], bcc: [] },
      own,
      'late@encryption.test',
      [],
    ),
  ).rejects.toThrow('dave@encryption.test (changed)')
})
it('requires review of a key first found after the accepted one was removed', async () => {
  const email = 'dave@encryption.test',
    added = await engine.generate('Dave', email),
    other = await engine.generate('Dave', email),
    [info] = await engine.inspect(other.publicKey, email)
  await service.addKey(email, added.publicKey, added.fingerprint, false)
  await service.removeKey(email, added.fingerprint)
  vi.mocked(publicFetch).mockResolvedValueOnce({
    status: 200,
    type: '',
    bytes: Buffer.from(info.binary),
  })
  await service.discover(email, true)
  expect((await service.readiness(own.accountId, own.id, [email])).recipients[0].status).toBe(
    'changed',
  )
})
it('refuses added keys that are private, unusable, unreadable, or for someone else', async () => {
  const email = 'dave@encryption.test',
    before = await service.status(),
    dave = await engine.generate('Dave', email)
  await expect(service.readKeys(email, dave.privateKey)).rejects.toThrow('private key')
  await expect(service.readKeys(email, 'not a key')).rejects.toThrow('contain a public key')
  await expect(service.readKeys(email, new Uint8Array([1, 2, 3]))).rejects.toThrow(
    'contain a public key',
  )
  await expect(service.readKeys(email, await file('alice-public.asc'))).rejects.toThrow(
    'This key is for alice@encryption.test, not dave@encryption.test.',
  )
  await expect(service.readKeys(own.email, await file('bob-public.asc'))).rejects.toThrow(
    'your own address',
  )
  // A file can hold several people's keys; only this contact's count.
  const both = (await file('alice-public.asc')).toString() + '\n' + dave.publicKey
  expect((await service.readKeys(email, both)).map((k) => k.fingerprint)).toEqual([
    dave.fingerprint,
  ])
  await expect(service.addKey(email, both, before.keys[0].fingerprint, true)).rejects.toThrow(
    'Choose a key',
  )
  await engine.load([dave])
  const revoked = await engine.revoke(dave.fingerprint)
  expect(await service.readKeys(email, revoked)).toMatchObject([
    { usable: false, problem: 'revoked' },
  ])
  await expect(service.addKey(email, revoked, dave.fingerprint, true)).rejects.toThrow(
    'cannot be used',
  )
  // A revocation counts wherever it is among several copies of the key.
  for (const copies of [
    [revoked, dave.publicKey],
    [dave.publicKey, revoked],
  ]) {
    expect(await service.readKeys(email, copies.join('\n'))).toMatchObject([
      { fingerprint: dave.fingerprint, usable: false, problem: 'revoked' },
    ])
    await expect(service.addKey(email, copies.join('\n'), dave.fingerprint, true)).rejects.toThrow(
      'cannot be used',
    )
  }
  expect(await service.status()).toEqual(before)
})
it('refuses a key whose revocation arrives while it is being added', async () => {
  const email = 'dave@encryption.test',
    dave = await engine.generate('Dave', email),
    inUse = await engine.generate('Dave', email),
    [found] = await engine.inspect(dave.publicKey, email)
  let merges = 0,
    release = () => {},
    reached = () => {}
  const waiting = new Promise<void>((resolve) => (reached = resolve)),
    released = new Promise<void>((resolve) => (release = resolve))
  const slow = new EncryptionService(store, () => {
    const transport = factory()
    return {
      ...transport,
      call: (async (method: string, ...args: unknown[]) => {
        const result = await (transport.call as Function)(method, ...args)
        // The preview merges first; the second merge is the one that is saved.
        if (method === 'mergePublic' && ++merges === 2) {
          reached()
          await released
        }
        return result
      }) as CryptoTransport['call'],
    }
  })
  await slow.init()
  const publish = (binary: Uint8Array) =>
    vi.mocked(publicFetch).mockResolvedValueOnce({
      status: 200,
      type: '',
      bytes: Buffer.from(binary),
    })
  publish(found.binary)
  await slow.discover(email, true)
  await slow.addKey(email, inUse.publicKey, inUse.fingerprint, true)
  await engine.load([dave])
  const [revoked] = await engine.inspect(await engine.revoke(dave.fingerprint), email)
  const adding = slow.addKey(email, dave.publicKey, dave.fingerprint, true)
  await waiting
  publish(revoked.binary)
  await slow.discover(email, true)
  release()
  await expect(adding).rejects.toThrow('cannot be used')
  // The revocation is kept, also on disk, and the key in use stays in use.
  const restarted = new EncryptionService(store, factory)
  await restarted.init()
  for (const current of [slow, restarted]) {
    const keys = (await current.status()).keys
    expect(keys.find((k) => k.fingerprint === dave.fingerprint)).toMatchObject({
      usable: false,
      problem: 'revoked',
      accepted: false,
      retired: true,
      sources: ['wkd'],
    })
    expect(keys.find((k) => k.fingerprint === inUse.fingerprint)).toMatchObject({
      usable: true,
      accepted: true,
      confirmed: true,
      retired: false,
    })
  }
  await slow.unlock('vault-password')
  const ready = await slow.readiness(own.accountId, own.id, [email])
  expect(ready.recipients[0]).toMatchObject({ status: 'ready', fingerprint: inUse.fingerprint })
  await slow.lock()
})
it('never revives a key it knows to be revoked from an older copy', async () => {
  const email = 'dave@encryption.test',
    dave = await engine.generate('Dave', email)
  await engine.load([dave])
  const [revoked] = await engine.inspect(await engine.revoke(dave.fingerprint), email)
  vi.mocked(publicFetch).mockResolvedValueOnce({
    status: 200,
    type: '',
    bytes: Buffer.from(revoked.binary),
  })
  await service.discover(email, true)
  expect(await service.readKeys(email, dave.publicKey)).toMatchObject([{ problem: 'revoked' }])
  await expect(service.addKey(email, dave.publicKey, dave.fingerprint, true)).rejects.toThrow(
    'cannot be used',
  )
})
it('exports and restores a Setup Message using a separate generated code and transfers encryption preference', async () => {
  await service.preference(own.accountId, own.id, true, true)
  const path = join(directory, 'setup.eml')
  vi.mocked(dialog.showSaveDialog).mockResolvedValue({ canceled: false, filePath: path })
  const exported = await service.transfer(own, 'export')
  expect(exported.code).toMatch(/^(\d{4}-){8}\d{4}$/)
  const mime = await readFile(path, 'utf8')
  expect(mime).not.toContain(exported.code!)
  expect(mime).not.toContain('BEGIN PGP PRIVATE KEY')
  const destination = join(directory, 'other-device'),
    otherStore = new JsonStore(destination)
  await otherStore.init()
  const other = new EncryptionService(otherStore, factory)
  await other.init()
  vi.mocked(dialog.showOpenDialog).mockResolvedValue({ canceled: false, filePaths: [path] })
  await expect(
    other.transfer(own, 'import', 'wrong code', 'other-vault-password'),
  ).rejects.toThrow()
  await other.transfer(own, 'import', exported.code, 'other-vault-password')
  const restored = await other.status()
  expect(restored.identities[0].fingerprint).toBe(
    (await service.status()).identities[0].fingerprint,
  )
  expect(restored.identities[0].prefer).toBe(true)
  expect((await other.read(message, await file('encrypted-signed.eml'))).text).toContain(
    'Secret fixture body.',
  )
  await other.lock()
})
