export type View = 'inbox' | 'starred' | 'archive' | 'sent' | 'drafts' | 'junk' | 'trash' | 'all'
export type ConnectionState = 'connecting' | 'connected' | 'offline' | 'authentication' | 'error'
/** How an account's avatar looks: a generated marble pattern, or a picture the user chose. */
export interface AccountAppearance {
  /** Varies the generated pattern; the account's address stands in until the user shuffles. */
  seed?: string
  /** A small square picture kept on this device, as a data URL. */
  image?: string
}
/** Colours for the generated account avatars, tuned to sit calmly on dark and light surfaces. */
export const avatarColors = ['#4b3fb5', '#a69aef', '#e7ae7c', '#d491ac', '#7caee4']
/** Tuned to read well as text and as a soft tint in both themes. */
export const accountColors = [
  '#a3a3ad',
  '#a69aef',
  '#7caee4',
  '#6fc0cc',
  '#83bba8',
  '#d9bd6a',
  '#e7ae7c',
  '#d491ac',
  '#e58f8f',
] as const
/** The first palette colour no other account uses, so new accounts stay distinguishable. */
export function nextAccountColor(used: string[]): string {
  const taken = new Set(used.map((c) => c.toLowerCase()))
  const free = accountColors.slice(1).find((c) => !taken.has(c))
  return free || accountColors[1 + (used.length % (accountColors.length - 1))]
}
export interface Account {
  id: string
  connectionId: string
  remoteId: string
  /** A private label shown only in this app, never sent to anyone. */
  name: string
  email: string
  /** The name recipients see in the From header; falls back to the server identity's name. */
  senderName?: string
  /**
   * Other addresses this account may send from, such as aliases set up with the provider. Only
   * IMAP accounts keep them here; JMAP servers list their own identities.
   */
  aliases?: Alias[]
  color: string
  seed?: string
  image?: string
  status: ConnectionState
  /** Why incoming mail is unavailable, when it is. */
  error?: string
  /** Set when the outgoing server rejected its login; incoming mail can still work. */
  outgoingError?: string
  sessionOnly?: boolean
  /** Absent on records saved before IMAP support, which were always JMAP. */
  protocol?: Protocol
  /** Actions this server cannot perform safely, each with an explanation to show instead. */
  limits?: AccountLimits
  /** Present while the local index is still catching up with the server. */
  indexing?: IndexingProgress
}
/** An address the provider delivers to this account and lets it send from. */
export interface Alias {
  /** Identifies the alias as a sending identity, so drafts and signatures follow it. */
  id: string
  email: string
  /** The name recipients see; falls back to the account's sender name. */
  name?: string
}
/** An alias to save; one without an ID is new. */
export type AliasInput = Omit<Alias, 'id'> & { id?: string }
export interface AccountLimits {
  move?: string
  destroy?: string
  /** The largest message this account can send, when its provider allows less than usual. */
  send?: { maxBytes: number; reason: string }
}
export interface IndexingProgress {
  indexed: number
  /** Messages the server reports; can grow while indexing. */
  total: number
  complete: boolean
}
export interface Mailbox {
  id: string
  accountId: string
  name: string
  role: string | null
  parentId: string | null
  totalEmails: number
  unreadEmails: number
  rights: {
    mayReadItems: boolean
    mayAddItems: boolean
    mayRemoveItems: boolean
    maySetSeen: boolean
    maySetKeywords: boolean
    mayCreateChild: boolean
    mayRename: boolean
    mayDelete: boolean
  }
}
export interface Address {
  name: string
  email: string
}
export interface Attachment {
  blobId: string
  name: string
  type: string
  size: number
  cid?: string
  disposition?: string
}
/** Explicit image loading for one open message. Encrypted mail also needs an unlocked vault. */
export type RemoteImageConsent = 'once' | 'encrypted'
export interface MailSecurity {
  encrypted: boolean
  state: 'decrypted' | 'locked' | 'missingKey' | 'integrityFailure' | 'signed'
  signature: 'valid' | 'invalid' | 'unknown' | 'unsigned'
  fingerprint?: string
  confirmed: boolean
  detail?: string
}
/** What a detected link does, when its email says so clearly. */
export type AuthLinkAction = 'signIn' | 'verifyEmail' | 'verify' | 'resetPassword'
/** A sign-in, verification, or password reset code or link found in an email. */
export interface AuthValue {
  type: 'code' | 'link'
  value: string
  action?: AuthLinkAction
}
/**
 * Finds the one code or link an email is about. `partial` marks text cut off at the end, so a
 * value touching the end may be incomplete and is never returned.
 */
export type AuthDetector = (input: {
  subject?: string
  text?: string
  html?: string
  partial?: boolean
}) => AuthValue | undefined
export interface Message {
  id: string
  accountId: string
  threadId: string
  subject: string
  from: Address[]
  to: Address[]
  cc: Address[]
  bcc: Address[]
  replyTo: Address[]
  receivedAt: string
  sentAt?: string
  preview: string
  keywords: Record<string, boolean>
  mailboxIds: Record<string, boolean>
  size: number
  hasAttachment: boolean
  html?: string
  text?: string
  attachments?: Attachment[]
  messageId?: string[]
  inReplyTo?: string[]
  references?: string[]
  unsubscribe?: { url: string; oneClick: boolean }
  security?: MailSecurity
  /** Revision of ciphertext, never a decrypted-body fingerprint. */
  protectedRevision?: string
  encryptionIntent?: boolean
  /** Derived from this message after decryption; never persisted separately. */
  authCandidate?: AuthValue
  /**
   * Set by a provider that can tell from a message's structure that it is neither signed nor
   * encrypted: its Content-Type and Autocrypt headers, which is all that reading it needs from
   * the full source. Main process only; removed before a message reaches the window.
   */
  plainSource?: Uint8Array
}
export interface Conversation {
  id: string
  accountId: string
  key: string
  subject: string
  from: Address[]
  preview: string
  receivedAt: string
  unread: boolean
  starred: boolean
  hasAttachment: boolean
  count: number
  messages: Message[]
  /**
   * The code or link of the message this row shows, found in its subject and opening text.
   * `messageId` is set whenever that message was checked, even when nothing was found.
   */
  auth?: { messageId: string; candidate?: AuthValue }
}
export interface Identity {
  id: string
  accountId: string
  name: string
  email: string
  mayDelete?: boolean
  textSignature?: string
  htmlSignature?: string
}
export interface MailQuery {
  view: View
  accountId?: string
  mailboxId?: string
  text?: string
  from?: string
  to?: string
  subject?: string
  after?: string
  before?: string
  hasAttachment?: boolean
  unread?: boolean
}
export interface QueryPage {
  items: Conversation[]
  next?: Record<string, number>
  total: number
  failedAccounts: string[]
  /** Accounts whose local index is still catching up; their results may be partial. */
  incompleteAccounts?: string[]
}
export interface StagedAttachment {
  id: string
  name: string
  type: string
  size: number
  blobId?: string
  cid?: string
}
export interface Draft {
  id: string
  accountId: string
  identityId: string
  to: Address[]
  cc: Address[]
  bcc: Address[]
  subject: string
  html: string
  text: string
  attachments: StagedAttachment[]
  updatedAt: string
  inReplyTo?: string[]
  references?: string[]
  replyThreadId?: string
  serverId?: string
  serverFingerprint?: string
  encryption?: 'none' | 'encrypt' | 'sign'
  encryptionRequired?: boolean
  downgradeConfirmed?: boolean
  earlierPlaintext?: boolean
  /** A redacted placeholder. Reload the draft after unlocking before editing it. */
  locked?: boolean
  status: 'local' | 'saving' | 'synced' | 'error' | 'sending' | 'uncertain' | 'sent'
  error?: string
  /** What kind of problem `error` describes, so the composer can offer the right recovery. */
  errorKind?: DraftErrorKind
}
export type DraftErrorKind =
  'conflict' | 'connection' | 'outgoingAuthentication' | 'certificate' | 'rejected'
export interface Settings {
  theme: 'dark' | 'light' | 'system'
  remoteImages: boolean
  notifications: boolean
  /** Copy fresh verification/reset codes and links on arrival, with a desktop notification. */
  autoCopyAuth?: boolean
  closeToTray: boolean
  /** Use the system window frame instead of inlark's title bar, after restarting. */
  systemTitleBar?: boolean
  defaultAccountId?: string
  signatures: Record<string, string>
  /** Identities whose signature is HTML code rather than plain text, keyed like `signatures`. */
  htmlSignatures?: Record<string, boolean>
  /** Where the reader goes after a conversation leaves the current view. */
  afterArchive?: 'next' | 'previous' | 'list'
  /**
   * How emails with their own design (backgrounds, layout tables, images) look while the app is
   * dark: converted to dark colours (the default), or on a white background as sent.
   */
  messageColors?: 'light' | 'dark'
  /** Seconds a sent message waits before it leaves, so it can still be undone. 0 sends at once. */
  undoSendSeconds?: UndoSendSeconds
  /**
   * Keyboard shortcuts changed from their defaults, by action. Each binding is a list of chords
   * pressed in turn, such as `['Mod+K']` or `['G', 'I']`; an empty list turns a shortcut off.
   */
  shortcuts?: Record<string, string[][]>
}
export const undoSendChoices = [0, 5, 10, 20, 30] as const
export type UndoSendSeconds = (typeof undoSendChoices)[number]
export const defaultSettings: Settings = {
  theme: 'dark',
  remoteImages: true,
  notifications: true,
  autoCopyAuth: true,
  closeToTray: true,
  systemTitleBar: false,
  signatures: {},
  undoSendSeconds: 5,
  messageColors: 'dark',
}
export type MailAction =
  | 'archive'
  | 'trash'
  | 'restore'
  | 'spam'
  | 'notSpam'
  | 'read'
  | 'unread'
  | 'star'
  | 'unstar'
  | 'move'
  | 'destroy'
export interface MutationTarget {
  accountId: string
  threadId: string
}
export interface MutationInput {
  targets: MutationTarget[]
  action: MailAction
  mailboxId?: string
}
export interface MutationResult {
  changed: number
  failures: string[]
  undoId?: string
  /** Present when Undo can restore only part of the change, counted in messages. */
  undoable?: number
}
export interface AccountDetails {
  name: string
  senderName: string
}
export type Protocol = 'jmap' | 'imap'
/** Implicit TLS from the first byte, or a plain connection that must upgrade with STARTTLS. */
export type TransportSecurity = 'tls' | 'starttls'
export interface ServerSettings {
  host: string
  port: number
  security: TransportSecurity
  username: string
  /** A certificate the user chose to trust for this server, in addition to public authorities. */
  certificate?: TrustedCertificate
}
/** Exactly one certificate, identified by its SHA-256 fingerprint. */
export interface TrustedCertificate {
  /** Upper-case hex pairs separated by colons, as shown to the user. */
  sha256: string
  pem: string
}
/**
 * Why a server's certificate isn't accepted. `changed` means it differs from the trusted one.
 * `expired` and `notYetValid` can't be trusted at all.
 */
export type CertificateProblem =
  'selfSigned' | 'unknownIssuer' | 'otherName' | 'changed' | 'expired' | 'notYetValid'
/** A certificate a server presented, read without signing in, for the user to review. */
export interface CertificateDetails extends TrustedCertificate {
  problem: CertificateProblem
  /** The common name, or else the organization, of the subject and issuer. */
  subject: string
  issuer: string
  /** The host names and addresses the certificate is valid for. */
  names: string[]
  validFrom: string
  validTo: string
}
export interface JmapConnectionConfig {
  protocol: 'jmap'
  serverUrl: string
  username: string
}
export interface ImapConnectionConfig {
  protocol: 'imap'
  /** The account's own address. Aliases are kept on the account. */
  email: string
  incoming: ServerSettings
  outgoing: ServerSettings
  /** When true the outgoing server uses the incoming password. */
  outgoingSameCredentials: boolean
}
export type ConnectionConfig = JmapConnectionConfig | ImapConnectionConfig
export type FolderRole = 'sent' | 'drafts' | 'archive' | 'junk' | 'trash'
export const folderRoles: FolderRole[] = ['sent', 'drafts', 'archive', 'junk', 'trash']
/** An existing folder for a role, or one inlark should create. `null` means none. */
export type FolderMappings = Partial<Record<FolderRole, { path: string; create?: boolean } | null>>
export interface FolderMappingReview {
  folders: { path: string; name: string }[]
  /**
   * `server` came from the server's special-use flags, `user` from an earlier choice. `name`
   * is only a guess from the folder's name and should be confirmed.
   */
  mappings: Partial<Record<FolderRole, { path: string; source: 'server' | 'user' | 'name' } | null>>
}
export interface ConnectInput {
  config: ConnectionConfig
  /** Absent when the account signs in with Microsoft. */
  password?: string
  /** Only used when the outgoing server has its own credentials. */
  outgoingPassword?: string
  /**
   * Signs in with Microsoft instead of a password. `grant` names a browser sign-in that just
   * finished; without it, the sign-in saved with `connectionId` is used again.
   */
  microsoft?: { grant?: string }
  name: string
  senderName?: string
  remember: boolean
  connectionId?: string
  folders?: FolderMappings
}
/** A saved connection as the renderer may see it: never includes passwords or tokens. */
export interface ConnectionSettings {
  connectionId: string
  name: string
  config: ConnectionConfig
  remember: boolean
  folders?: FolderMappings
  /** The connection signs in with Microsoft and still has that sign-in. */
  microsoft?: boolean
}
/** A Microsoft sign-in waiting in the browser. `url` lets the user open the page again. */
export interface MicrosoftSignInStart {
  id: string
  url: string
}
/** A finished Microsoft sign-in. Its tokens stay in the main process; `grant` refers to them. */
export interface MicrosoftSignIn {
  grant: string
  /** The address Microsoft signed in, which can differ from the one typed in inlark. */
  email?: string
  /** An Outlook.com, Hotmail, Live or MSN account, as opposed to a work or school one. */
  personal: boolean
}
/**
 * How a Microsoft sign-in ended. `adminApproval` means the user's organization has to approve
 * inlark before anyone in it can sign in. `sentBack` means Microsoft's page returned the person
 * without signing them in, and what it said doesn't tell whether they changed their mind or an
 * administrator's approval is needed or was just asked for.
 */
export type MicrosoftSignInResult =
  | ({ ok: true } & MicrosoftSignIn)
  | {
      ok: false
      reason: 'cancelled' | 'timeout' | 'adminApproval' | 'sentBack' | 'failed'
      message: string
    }
/**
 * Something the user or their administrator can do about a refused connection:
 * - `outlookImap`: the Outlook.com mailbox has IMAP switched off, which is its default.
 * - `microsoftImapAdmin`: a work or school mailbox has IMAP switched off by its organization.
 * - `microsoftSignIn`: the Microsoft sign-in is missing or no longer valid.
 */
export type ConnectionFix = 'outlookImap' | 'microsoftImapAdmin' | 'microsoftSignIn'
/**
 * `mx` means the domain's mail exchanger belongs to a provider whose settings inlark knows.
 * `cname` means the domain points mail apps at such a provider, as Microsoft 365 domains do.
 */
export type DiscoverySource =
  'jmap-srv' | 'jmap-well-known' | 'autoconfig' | 'imap-srv' | 'directory' | 'mx' | 'cname'
export type DiscoveryCandidate =
  | { protocol: 'jmap'; source: DiscoverySource; serverUrl: string; username: string }
  | {
      protocol: 'imap'
      source: DiscoverySource
      incoming: ServerSettings
      outgoing: ServerSettings
      /** The provider name from a configuration file, shown for recognition only. */
      provider?: string
    }
export interface DiscoveryResult {
  email: string
  domain: string
  /** In order of preference; JMAP always precedes IMAP. */
  candidates: DiscoveryCandidate[]
}
export interface ConnectionCheck {
  ok: boolean
  error?: string
  /** Set when inlark can walk the user through resolving the error. */
  fix?: ConnectionFix
  /** Shown in place of "Signed in" when the server works, but not in the usual way. */
  note?: string
  /** The certificate that stopped the connection, when the user may be able to trust it. */
  certificate?: CertificateDetails
}
export interface ConnectionTest {
  incoming: ConnectionCheck
  /** Absent for JMAP, which submits through the same connection. */
  outgoing?: ConnectionCheck
  folders?: FolderMappingReview
}
export interface ProviderCapabilities {
  mail: boolean
  submission: boolean
  push: boolean
  maxObjectsInGet: number
  maxObjectsInSet: number
  maxUploadSize: number
  /** Attachments must be uploaded before a draft can reference them (JMAP blobs). */
  blobUpload?: boolean
  /** A message lives in exactly one folder, so adding a folder without removing one copies it. */
  exclusiveMailboxes?: boolean
  /** `client` means the app must file its own Sent copy after submission. */
  sentCopy?: 'server' | 'client'
}
export interface ProviderPage {
  items: Conversation[]
  /** Absolute query positions for a sparse page, when missing IDs left gaps in the rows. */
  positions?: number[]
  total: number
  next?: number
  /** The local index has not caught up yet, so this page may miss older mail. */
  incomplete?: boolean
}
/**
 * A provider-neutral change to one message. `true` adds a folder or keyword, `false` removes it.
 * Each provider translates this into its own protocol operations.
 */
export interface MessageChange {
  mailboxes?: Record<string, boolean>
  keywords?: Record<string, boolean>
}
export type MessageChanges = Record<string, MessageChange>
/** A message ready for submission, persisted before any network send. */
export interface OutgoingMessage {
  /** The RFC 5322 Message-ID, without angle brackets. Unique per send attempt. */
  messageId: string
  /** The server-side email, for providers that submit stored messages (JMAP). */
  emailId?: string
  /** Complete MIME without Bcc headers, for providers that transmit it themselves (SMTP). */
  mime?: Uint8Array
  /**
   * `to` lists every recipient. `bcc` repeats the ones the message's headers leave out, for a
   * way of sending that reads recipients from the message instead of an envelope.
   */
  envelope: { from: string; to: string[]; bcc?: string[] }
}
export interface SubmissionOutcome {
  accepted: string[]
  rejected: { email: string; reason: string }[]
}
export interface ProviderEvent {
  type: 'changed' | 'status' | 'indexing'
  accountId?: string
  state?: ConnectionState
  message?: string
  indexing?: IndexingProgress
  /** Set for changes found by historical indexing, which must never notify. */
  historical?: boolean
  /** The account's new Email state, when the server announced it with the change. */
  emailState?: string
}
/**
 * How soon a server request should run when a provider has to queue them: what the user is
 * waiting for first, then lists and prefetches, then background checks.
 */
export type RequestPriority = 'interactive' | 'normal' | 'background'
export interface MailProvider {
  readonly capabilities: ProviderCapabilities
  connect(): Promise<Account[]>
  /** Signs in to the outgoing server without sending anything (SMTP providers only). */
  verifyOutgoing?(): Promise<void>
  /**
   * Reads the certificate a server presents without signing in. Undefined when the certificate
   * would be accepted or can't be read.
   */
  inspectCertificate?(server: 'incoming' | 'outgoing'): Promise<CertificateDetails | undefined>
  /** Releases resources asynchronously, e.g. closing a local index before its files are removed. */
  close?(): Promise<void>
  mailboxes(account: Account): Promise<Mailbox[]>
  identities(account: Account): Promise<Identity[]>
  query(
    account: Account,
    query: MailQuery,
    position?: number,
    limit?: number,
  ): Promise<ProviderPage>
  conversation(account: Account, threadId: string): Promise<Message[]>
  getStateToken(account: Account): string | undefined
  update(
    account: Account,
    changes: MessageChanges,
    destroy?: string[],
    expectedState?: string,
  ): Promise<{
    updated: string[]
    /** Subset of updated IDs with a verified destination. Omit when all can be undone. */
    undoable?: string[]
    failures: string[]
  }>
  conversationMetadata(account: Account, threadIds: string[]): Promise<Message[]>
  messages(account: Account, ids: string[], bodies?: boolean): Promise<Message[]>
  folder(
    account: Account,
    operation: 'create' | 'rename' | 'delete',
    id?: string,
    name?: string,
    parentId?: string,
  ): Promise<void>
  upload(account: Account, data: Uint8Array, type: string): Promise<string>
  download(account: Account, attachment: Attachment): Promise<Uint8Array>
  rawMessage?(account: Account, messageId: string, maxBytes: number): Promise<Uint8Array>
  /** Bounded recent header-only samples for Autocrypt, including messages without a key header. */
  encryptionHints?(
    account: Account,
    email: string,
  ): Promise<{ message: Message; headers: Uint8Array }[]>
  createDraft(
    account: Account,
    draft: Draft,
    messageId?: string,
    mime?: Uint8Array,
  ): Promise<string>
  /** Builds or stores the message to send. Must not transmit anything to recipients. */
  prepareSubmission(
    account: Account,
    draft: Draft,
    messageId: string,
    mime?: Uint8Array,
  ): Promise<OutgoingMessage>
  /**
   * Sends a prepared message once. Throws `submissionRejected` when nothing was accepted,
   * `submissionUncertain` when the outcome is unknown, and other codes when sending never began.
   */
  submit(account: Account, message: OutgoingMessage, identityId: string): Promise<SubmissionOutcome>
  /** Whether the server proves this message was submitted. A Sent copy alone is not proof. */
  submissionExists(account: Account, message: OutgoingMessage): Promise<boolean>
  /**
   * Files a Sent copy for providers that do not do so themselves. Returns `server` when a copy
   * with the same Message-ID already exists. Throws `filingUncertain` when an append may have
   * completed without confirmation.
   */
  fileSentCopy?(account: Account, message: OutgoingMessage): Promise<'filed' | 'server'>
  folderMappings?(account: Account): Promise<FolderMappingReview>
  setFolderMappings?(account: Account, mappings: FolderMappings): Promise<FolderMappingReview>
  subscribe(listener: (event: ProviderEvent) => void): () => void
  dispose(): void
}
export type AppEvent =
  | { type: 'encryption'; locked: boolean }
  | { type: 'unread'; count: number }
  | { type: 'changed'; accountId?: string }
  | { type: 'accounts'; accounts: Account[] }
  | { type: 'mailto'; url: string }
  | { type: 'open'; accountId: string; threadId: string }
  | { type: 'progress'; completed: number; total: number }
  | { type: 'submissions'; submissions: SubmissionSummary[] }
  | { type: 'held'; held: HeldSend[] }
  | {
      type: 'sendFinished'
      draftId: string
      accountId: string
      subject: string
      /** Present when the message was submitted, even if delivery is unconfirmed. */
      result?: SendResult
      /** Why nothing was sent; the draft keeps the same explanation. */
      error?: string
    }
  | { type: 'update'; status: UpdateStatus }
export type UpdateStatus =
  | { phase: 'idle' }
  | { phase: 'downloading'; version: string; percent: number }
  | { phase: 'ready'; version: string }
  | { phase: 'manual'; version: string }
export interface SendResult {
  status: 'sent' | 'partial' | 'uncertain'
  message: string
  /** `pending` means the message was sent but its Sent copy is not filed yet. */
  sentCopy?: 'filed' | 'pending'
  /** Recipients the server refused while accepting others. */
  rejected?: Address[]
}
/** A message waiting out its undo window. Nothing has left the device yet. */
export interface HeldSend {
  draftId: string
  accountId: string
  subject: string
  /** When the message leaves unless it is undone first. */
  sendAt: string
}
/** The state of a send that still needs the user's attention. Contains no message body. */
export interface SubmissionSummary {
  draftId: string
  accountId: string
  subject: string
  at: string
  /** `unsent`: inlark closed during the undo window, so the message never left. */
  state: 'sent' | 'partial' | 'uncertain' | 'unsent'
  sentCopy?: 'pending' | 'uncertain' | 'failed'
  rejected?: Address[]
  error?: string
}
export interface Bootstrap {
  accounts: Account[]
  settings: Settings
  secureStorage: boolean
  demo: boolean
  version: string
}
export interface EncryptionKeySummary {
  fingerprint: string
  email: string
  /** `import` is a private key of the user's own; `manual` a public key they added for a contact. */
  sources: ('own' | 'import' | 'wkd' | 'autocrypt' | 'gossip' | 'manual')[]
  confirmed: boolean
  accepted: boolean
  usable: boolean
  problem?: string
  publicKey: string
  retired?: boolean
  backup?: 'needed' | 'postponed' | 'done'
}
/** A contact's public key read from a file or pasted text, before anything is saved. */
export interface EncryptionKeyPreview {
  fingerprint: string
  name?: string
  created: string
  expires?: string
  usable: boolean
  problem?: string
}
export interface EncryptionIdentity {
  accountId: string
  identityId: string
  email: string
  fingerprint: string
  enabled: boolean
  prefer: boolean
}
export interface EncryptionStatus {
  vault: 'absent' | 'locked' | 'unlocked'
  protection?: 'os' | 'password'
  identities: EncryptionIdentity[]
  keys: EncryptionKeySummary[]
}
export interface RecipientReadiness {
  email: string
  status: 'ready' | 'missing' | 'expired' | 'revoked' | 'unusable' | 'changed' | 'conflict'
  fingerprint?: string
  confirmed: boolean
  prefers: boolean
}
export interface EncryptionReadiness {
  senderReady: boolean
  recipients: RecipientReadiness[]
  recommend: boolean
}
export interface StartupPreferences {
  enabled?: boolean
  startMinimized?: boolean
}
export interface StartupStatus {
  supported: boolean
  enabled: boolean
  startMinimized: boolean
  requiresApproval: boolean
  error?: string
}
export interface DesktopMailAPI {
  startupStatus(): Promise<StartupStatus>
  setStartup(preferences: StartupPreferences): Promise<StartupStatus>
  encryptionStatus(): Promise<EncryptionStatus>
  setupEncryption(input: {
    accountId: string
    identityId: string
    action: 'create' | 'import' | 'replace' | 'historical'
    password?: string
    keyPassword?: string
    importReplacement?: boolean
  }): Promise<EncryptionStatus>
  setEncryptionPreference(
    accountId: string,
    identityId: string,
    enabled: boolean,
    prefer: boolean,
  ): Promise<EncryptionStatus>
  exportEncryptionKey(
    fingerprint: string,
    kind: 'public' | 'backup',
    password?: string,
  ): Promise<void>
  revokeEncryptionKey(fingerprint: string): Promise<EncryptionStatus>
  postponeEncryptionBackup(fingerprint: string): Promise<EncryptionStatus>
  discoverEncryptionKeys(email: string, refresh?: boolean): Promise<EncryptionKeySummary[]>
  /** Reads a contact's public keys from a file or pasted text without saving them. */
  readEncryptionKeys(email: string, data: string | Uint8Array): Promise<EncryptionKeyPreview[]>
  /** Saves one of those keys and uses it for the contact. */
  addEncryptionKey(
    email: string,
    data: string | Uint8Array,
    fingerprint: string,
    confirmed: boolean,
  ): Promise<EncryptionStatus>
  /** Forgets a key added by hand. */
  removeEncryptionKey(email: string, fingerprint: string): Promise<EncryptionStatus>
  acceptEncryptionKey(
    email: string,
    fingerprint: string,
    confirmed: boolean,
  ): Promise<EncryptionStatus>
  encryptionReadiness(
    accountId: string,
    identityId: string,
    recipients: string[],
  ): Promise<EncryptionReadiness>
  unlockEncryption(password?: string): Promise<EncryptionStatus>
  lockEncryption(): Promise<void>
  transferEncryption(input: {
    accountId: string
    identityId: string
    action: 'export' | 'import'
    code?: string
    password?: string
  }): Promise<{ code?: string }>

  bootstrap(): Promise<Bootstrap>
  updateStatus(): Promise<UpdateStatus>
  ready(): Promise<void>
  discover(email: string): Promise<DiscoveryResult>
  /**
   * Opens Microsoft's sign-in page in the user's browser. `email` only prefills that page.
   * Follow with `finishMicrosoftSignIn`, which resolves when the browser comes back.
   */
  startMicrosoftSignIn(email: string): Promise<MicrosoftSignInStart>
  finishMicrosoftSignIn(id: string): Promise<MicrosoftSignInResult>
  cancelMicrosoftSignIn(id: string): Promise<void>
  /** Checks a login without saving it. Nothing is sent to any recipient. */
  testConnection(input: ConnectInput): Promise<ConnectionTest>
  connect(input: ConnectInput): Promise<Account[]>
  connectionSettings(connectionId: string): Promise<ConnectionSettings>
  folderMappings(accountId: string): Promise<FolderMappingReview>
  setFolderMappings(accountId: string, mappings: FolderMappings): Promise<FolderMappingReview>
  disconnect(connectionId: string): Promise<void>
  reconnect(connectionId: string): Promise<void>
  updateAccount(accountId: string, appearance: AccountAppearance): Promise<Account[]>
  updateAccountDetails(accountId: string, details: AccountDetails): Promise<Account[]>
  /** Replaces an IMAP account's aliases. The provider must already deliver and accept them. */
  setAliases(accountId: string, aliases: AliasInput[]): Promise<Account[]>
  mailboxes(accountId: string): Promise<Mailbox[]>
  identities(accountId: string): Promise<Identity[]>
  query(query: MailQuery, cursor?: Record<string, number>): Promise<QueryPage>
  /** `prefetch` loads a conversation the user may open next, after what they are waiting for. */
  conversation(accountId: string, threadId: string, prefetch?: boolean): Promise<Message[]>
  mutate(input: MutationInput): Promise<MutationResult>
  mutateAll(query: MailQuery, action: MailAction): Promise<MutationResult>
  undo(id: string): Promise<MutationResult>
  folder(input: {
    accountId: string
    operation: 'create' | 'rename' | 'delete'
    id?: string
    name?: string
    parentId?: string
  }): Promise<void>
  drafts(): Promise<Draft[]>
  resumeDraft(accountId: string, messageId: string): Promise<Draft>
  stageRemoteAttachments(
    accountId: string,
    attachments: Attachment[],
    protectedDraft?: boolean,
  ): Promise<StagedAttachment[]>
  saveDraft(draft: Draft): Promise<Draft>
  syncDraft(draft: Draft): Promise<Draft>
  deleteDraft(id: string): Promise<void>
  /** Deletes a draft that exists only on the server, such as one started in another client. */
  deleteServerDraft(accountId: string, messageId: string): Promise<void>
  send(draft: Draft): Promise<SendResult>
  /**
   * Holds a message for the undo window, then sends it. The outcome arrives as a
   * `sendFinished` event, because the composer has closed by then.
   */
  holdSend(draft: Draft): Promise<HeldSend>
  heldSends(): Promise<HeldSend[]>
  /** Stops a held message before it leaves and returns its draft for editing. */
  cancelSend(draftId: string): Promise<Draft>
  /** Sends a held message without waiting for the rest of its undo window. */
  sendNow(draftId: string): Promise<void>
  reconcile(draftId: string): Promise<SendResult>
  submissions(): Promise<SubmissionSummary[]>
  /** Retries only the Sent copy of a message that was already sent. */
  retrySentCopy(draftId: string): Promise<SendResult>
  /** Starts a new draft addressed only to the recipients a partial send refused. */
  recoverRejected(draftId: string): Promise<Draft>
  /** Starts a new draft from an unconfirmed send; the unconfirmed record is kept. */
  replaceUncertain(draftId: string): Promise<Draft>
  dismissSubmission(draftId: string): Promise<void>
  stageAttachments(protectedDraft?: boolean): Promise<StagedAttachment[]>
  attachment(accountId: string, attachment: Attachment, open: boolean): Promise<void>
  inlineImage(accountId: string, attachment: Attachment): Promise<string>
  remoteImage(url: string, consent?: RemoteImageConsent): Promise<string | null>
  senderAvatar(email: string): Promise<string | null>
  unsubscribe(
    accountId: string,
    messageId: string,
  ): Promise<{ kind: 'done' | 'mailto' | 'browser'; url?: string }>
  openExternal(url: string): Promise<void>
  settings(settings: Settings): Promise<Settings>
  restart(): Promise<void>
  diagnostics(): Promise<string>
  onEvent(listener: (event: AppEvent) => void): () => void
}
