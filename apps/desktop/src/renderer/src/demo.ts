import {
  accountKey,
  conversationFromMessages,
  defaultSettings,
  folderRoles,
  friendlyError,
  googleCandidate,
  googleLoginError,
  isGmailAddress,
  isGoogleMailHost,
  isMicrosoftMailHost,
  mergePages,
  microsoftCandidate,
  nextAccountColor,
  type Account,
  type AppEvent,
  type AuthValue,
  type CertificateDetails,
  type ConnectInput,
  type ConnectionCheck,
  type ConnectionConfig,
  type ConnectionTest,
  type DesktopMailAPI,
  type DiscoveryCandidate,
  type Draft,
  type EncryptionKeySummary,
  type EncryptionReadiness,
  type EncryptionStatus,
  type RecipientReadiness,
  type FolderMappingReview,
  type FolderMappings,
  type HeldSend,
  type MicrosoftSignInResult,
  type Mailbox,
  type Message,
  type MailQuery,
  type MutationInput,
  type ServerSettings,
  type SubmissionSummary,
} from '@inlark/core'
import { longDate } from './mail-date'
import { version as packagedVersion } from '../../../package.json'

const names = ['Personal', 'Studio', 'Projects', 'Community', 'Archive']
const emails = [
  'personal@example.com',
  'studio@example.com',
  'projects@example.com',
  'community@example.com',
  'archive@example.com',
]
const palette = ['#a69aef', '#83bba8', '#e7ae7c', '#7caee4', '#d491ac']
/**
 * The sample accounts cover the states the account settings must explain: a JMAP account, an
 * IMAP account still indexing, one whose server can't delete permanently, one whose outgoing
 * login failed, and a legacy record saved before the protocol was stored.
 */
const demoStates: Partial<Account>[] = [
  { protocol: 'jmap' },
  {
    protocol: 'imap',
    indexing: { indexed: 12_340, total: 50_000, complete: false },
    aliases: [{ id: 'studio-hello', email: 'hello@studio.example.com', name: 'Paul at Studio' }],
  },
  {
    protocol: 'imap',
    limits: {
      move: 'This server can’t move messages between folders without risking duplicates.',
      destroy:
        'This server can’t delete messages permanently without affecting other messages in the folder.',
    },
  },
  { protocol: 'imap', outgoingError: 'The outgoing server rejected the username or password.' },
  {},
]
/** “?welcome” starts with nothing connected, to show what a first launch looks like. */
const welcome =
  typeof location !== 'undefined' && new URLSearchParams(location.search).has('welcome')
export const demoAccounts: Account[] = welcome
  ? []
  : names.map((name, i) => ({
      id: accountKey('demo-' + i, 'mail'),
      connectionId: 'demo-' + i,
      remoteId: 'mail',
      name,
      email: emails[i],
      color: palette[i],
      status: 'connected',
      ...demoStates[i],
    }))
const catalog = [
  [
    'GitHub',
    'notifications@github.com',
    'Your weekly development digest',
    'A little progress, every day. Here’s what happened in your repositories this week.',
    'notifications',
  ],
  [
    'OpenRouter',
    'notifications@openrouter.ai',
    '813718 is your verification code',
    'Enter this code to finish signing in to OpenRouter. It expires in 10 minutes.',
    'notifications',
  ],
  [
    'Hetzner',
    'billing@hetzner.com',
    'Your invoice for September is ready',
    'Your monthly invoice is now available. Thank you for building with us.',
    'invoice',
  ],
  [
    'Maya Chen',
    'maya.chen@gmail.com',
    'A few thoughts on the new direction',
    'Hey Paul, I took another look at the explorations. The quieter direction feels right.',
    'personal',
  ],
  [
    'Vercel',
    'notifications@vercel.com',
    'Production deployment completed',
    'Everything is looking good. Your latest deployment is now live.',
    'deployment',
  ],
  [
    'Linear',
    'notifications@linear.app',
    'Your sign-in link for Linear',
    'Use the button below to sign in to your workspace. The link expires in 15 minutes.',
    'notifications',
  ],
  [
    'Stripe',
    'receipts@stripe.com',
    'Your receipt from Linear',
    'Thanks for your payment. Your receipt is attached for your records.',
    'invoice',
  ],
  [
    'Figma',
    'updates@figma.com',
    'Alex left a comment in Brand explorations',
    '“Really like where this is going. Let’s try the second variation with a little more space.”',
    'personal',
  ],
  [
    'Plausible',
    'reports@plausible.io',
    'Your weekly website report',
    'A quick look at how your website did this week. 1,284 visitors, up 12% from last week.',
    'report',
  ],
  [
    'Cal.com',
    'notifications@cal.com',
    'Confirmed: Catch-up with Alex',
    'Thursday, September 24 at 10:00 AM. The details are inside.',
    'calendar',
  ],
  [
    'Resend',
    'notifications@resend.com',
    'Your domain has been verified',
    'You’re all set. You can now send emails from your custom domain.',
    'deployment',
  ],
  [
    'GitLab',
    'notifications@gitlab.com',
    'Pipeline passed · update dependencies',
    'All checks passed for your latest commit on the main branch.',
    'deployment',
  ],
  [
    'Daniel Fischer',
    'daniel.fischer@outlook.com',
    'Re: Coffee sometime next week?',
    'Tuesday works for me! There’s a new place around the corner I’ve been meaning to try.',
    'personal',
  ],
  [
    'Cloudflare',
    'notifications@cloudflare.com',
    'Monthly security overview',
    'Your sites stayed protected this month. Here’s your September overview.',
    'report',
  ],
  [
    'Medium',
    'digest@medium.com',
    'A few things worth reading',
    'This week: thoughtful interfaces, small tools, and making room for better work.',
    'newsletter',
  ],
  [
    'Lena Weber',
    'lena.weber@fastmail.com',
    'The final files are in the folder',
    'Just uploaded the final exports. Everything should be ready for tomorrow.',
    'personal',
  ],
  [
    'Proton',
    'account@proton.me',
    'Your account recovery details',
    'A reminder to keep your recovery information somewhere safe.',
    'notifications',
  ],
  [
    'Amazon',
    'orders@amazon.com',
    'Your order is on its way',
    'Good news, your package has shipped. You can follow its journey inside.',
    'invoice',
  ],
  [
    'Linear',
    'notifications@linear.app',
    'September workspace summary',
    'A look back at what your team shipped, and what’s coming next.',
    'report',
  ],
  [
    'Notion',
    'notifications@notion.so',
    'You were mentioned in Project notes',
    'A new comment is waiting for you in your shared workspace.',
    'personal',
  ],
  [
    'Buttondown',
    'news@buttondown.email',
    'Notes on building things slowly',
    'A small collection of ideas, tools, and things that caught our attention.',
    'newsletter',
  ],
  [
    'DigitalOcean',
    'billing@digitalocean.com',
    'Your account balance has been updated',
    'We’ve received your payment. No further action is needed.',
    'invoice',
  ],
  [
    'OpenAI',
    'updates@tm.openai.com',
    'New research and product updates',
    'A short roundup of the latest tools, research, and product news.',
    'newsletter',
  ],
]
const referenceTime = new Date()
referenceTime.setHours(11, 42, 0, 0)
const listeners = new Set<(event: AppEvent) => void>()
const changes = new Map<string, Message | null>()
const undoStack = new Map<string, [string, Message | null | undefined][]>()
const drafts = new Map<string, Draft>()
let settings = { ...defaultSettings }
const rights = {
  mayReadItems: true,
  mayAddItems: true,
  mayRemoveItems: true,
  maySetSeen: true,
  maySetKeywords: true,
  mayCreateChild: true,
  mayRename: true,
  mayDelete: true,
}
const folders = new Map<string, Mailbox[]>()
const stress = typeof location !== 'undefined' && new URLSearchParams(location.search).has('stress')
const perAccount = stress ? 50_000 : 36
const demoImageHost = 'https://demo.inlark.test/'
const demoImageUrl = (kind: string, name: string) =>
  demoImageHost + kind + '/' + encodeURIComponent(name)
const svg = (width: number, height: number, content: string) =>
  'data:image/svg+xml;charset=utf-8,' +
  encodeURIComponent(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}">${content}</svg>`,
  )
/** Logos for the designed demo emails, drawn the way senders draw them: for white paper. */
function demoImage(url: string): string | null {
  if (!url.startsWith(demoImageHost)) return null
  const [kind, encoded = ''] = url.slice(demoImageHost.length).split('/')
  const name = decodeURIComponent(encoded).replace(/[<>&"']/g, '')
  const width = 52 + name.length * 15
  const text = (x: number, y: number, fill: string) =>
    `<text x="${x}" y="${y}" font-family="Arial, Helvetica, sans-serif" font-size="24" font-weight="700" fill="${fill}">${name}</text>`
  if (kind === 'ink')
    return svg(
      width,
      36,
      '<circle cx="16" cy="18" r="11" fill="none" stroke="#111" stroke-width="5"/>' +
        text(38, 27, '#111'),
    )
  if (kind === 'light')
    return svg(width, 36, '<circle cx="16" cy="18" r="11" fill="#fff"/>' + text(38, 27, '#fff'))
  if (kind === 'brand')
    return svg(
      width + 14,
      36,
      '<circle cx="14" cy="18" r="10" fill="#ef4444"/><circle cx="27" cy="18" r="10" fill="#f59e0b"/><circle cx="40" cy="18" r="10" fill="#3b82f6"/>' +
        text(58, 27, '#1e293b'),
    )
  if (kind === 'boxed')
    return svg(
      width + 24,
      52,
      '<rect width="100%" height="100%" fill="#fff"/><rect x="14" y="14" width="24" height="24" fill="#d0021b"/>' +
        text(48, 35, '#111'),
    )
  return null
}
/** A newsletter laid out on a grey wrapper and white card, with a logo drawn for white. */
const newsletterBody = (name: string, subject: string, preview: string) => `
<span style="color:#ffffff;font-size:1px;line-height:1px">${preview}</span>
<table width="100%" bgcolor="#f4f4f5" cellpadding="0" cellspacing="0" style="font-family:Arial,Helvetica,sans-serif"><tr><td align="center" style="padding:28px 12px">
<table width="560" cellpadding="0" cellspacing="0" style="max-width:560px;background:#ffffff;border:1px solid #e4e4e7;border-radius:8px">
<tr><td style="padding:26px 32px 0"><img src="${demoImageUrl('ink', name)}" alt="${name}"></td></tr>
<tr><td style="padding:18px 32px 28px">
<h1 style="font-size:24px;line-height:1.3;color:#18181b;margin:0 0 12px">${subject}</h1>
<p style="color:#52525b;font-size:15px;line-height:1.65;margin:0 0 22px">${preview} We picked three pieces worth a slow read, and one small tool we keep coming back to.</p>
<table cellpadding="0" cellspacing="0"><tr><td style="background:#2563eb;border-radius:6px;padding:11px 20px"><a href="https://example.com/read" style="color:#ffffff;text-decoration:none;font-weight:bold;font-size:14px">Read this issue</a></td></tr></table>
<p style="border-top:1px solid #e4e4e7;margin:28px 0 0;padding-top:18px;color:#71717a;font-size:13px;line-height:1.6"><span style="background:#fef3c7;color:#92400e;padding:2px 7px;border-radius:4px;font-weight:bold;font-size:11px">NEW</span>&nbsp; Replies to this email reach a real person.</p>
</td></tr></table>
<p style="color:#a1a1aa;font-size:11px;margin:16px 0 0">You’re receiving this because you subscribed to ${name}. <a href="https://example.com/unsubscribe" style="color:#a1a1aa">Unsubscribe</a></p>
</td></tr></table>`
/** A newsletter its sender already designed for a dark background. */
const darkNewsletterBody = (name: string, subject: string, preview: string) => `
<table width="100%" bgcolor="#0b0b0f" cellpadding="0" cellspacing="0" style="font-family:Georgia,serif"><tr><td align="center" style="padding:36px 28px">
<img src="${demoImageUrl('light', name)}" alt="${name}">
<h1 style="color:#ffffff;font-size:26px;font-weight:normal;margin:22px 0 10px">${subject}</h1>
<p style="color:#9ca3af;font-size:16px;line-height:1.7;margin:0 0 24px">${preview}</p>
<table cellpadding="0" cellspacing="0"><tr><td style="background:#22d3ee;border-radius:999px;padding:11px 22px"><a href="https://example.com/read" style="color:#0b0b0f;font-family:Arial,sans-serif;font-weight:bold;font-size:14px;text-decoration:none">Read online</a></td></tr></table>
<p style="color:#6b7280;font-size:12px;margin:26px 0 0">You subscribed at ${name.toLowerCase()}.email · <a href="https://example.com/unsubscribe" style="color:#6b7280">Unsubscribe</a></p>
</td></tr></table>`
const pill = (text: string, background: string, color: string) =>
  `<span style="background:${background};color:${color};border-radius:10px;padding:2px 8px;font-size:12px">${text}</span>`
/** A weekly report: a colourful logo, a zebra-striped table and coloured change pills. */
const reportBody = (name: string, subject: string, preview: string) => `
<table width="100%" cellpadding="0" cellspacing="0" bgcolor="#ffffff" style="font-family:-apple-system,'Segoe UI',Helvetica,Arial,sans-serif"><tr><td style="padding:26px 30px">
<img src="${demoImageUrl('brand', name)}" alt="${name}">
<h2 style="color:#111827;font-size:20px;margin:20px 0 4px">${subject}</h2>
<p style="color:#6b7280;font-size:13px;margin:0 0 18px">${preview}</p>
<table width="100%" cellpadding="10" cellspacing="0" style="border:1px solid #e5e7eb;border-collapse:collapse;font-size:14px;color:#374151">
<tr style="background:#f9fafb"><td style="border-bottom:1px solid #e5e7eb;font-weight:600">This week</td><td align="right" style="border-bottom:1px solid #e5e7eb;font-weight:600">Total</td><td align="right" style="border-bottom:1px solid #e5e7eb;font-weight:600">Change</td></tr>
<tr><td style="border-bottom:1px solid #e5e7eb">Visitors</td><td align="right" style="border-bottom:1px solid #e5e7eb">1,284</td><td align="right" style="border-bottom:1px solid #e5e7eb">${pill('+12%', '#dcfce7', '#166534')}</td></tr>
<tr style="background:#f9fafb"><td style="border-bottom:1px solid #e5e7eb">Requests</td><td align="right" style="border-bottom:1px solid #e5e7eb">48.2k</td><td align="right" style="border-bottom:1px solid #e5e7eb">${pill('+8%', '#dcfce7', '#166534')}</td></tr>
<tr><td>Errors</td><td align="right">0.4%</td><td align="right">${pill('+0.1%', '#fee2e2', '#991b1b')}</td></tr>
</table>
<p style="color:#9ca3af;font-size:12px;margin:18px 0 0">Sent by ${name} · You can change how often you get reports in your settings.</p>
</td></tr></table>`
/** A deployment notice: a logo saved on a white box, a status pill and a code block. */
const deploymentBody = (name: string, subject: string, preview: string) => `
<div style="font-family:-apple-system,'Segoe UI',Helvetica,Arial,sans-serif;font-size:14px;color:#24292f;background:#ffffff">
<img src="${demoImageUrl('boxed', name)}" alt="${name}">
<p style="margin:16px 0 6px"><b>${subject}</b> &nbsp;<span style="background:#dafbe1;color:#1a7f37;border:1px solid #aceebb;border-radius:12px;padding:1px 8px;font-size:12px">Ready</span></p>
<p style="color:#57606a;font-size:13px;margin:0 0 12px">${preview}</p>
<pre style="background:#f6f8fa;border:1px solid #d0d7de;border-radius:6px;padding:10px 12px;font-size:12px;color:#24292f;margin:0 0 14px"><span style="color:#6e7781">$</span> git log -1 --oneline
<span style="color:#9a6700">4f2a9c1</span> <span style="color:#0550ae">(HEAD -&gt; main)</span> update dependencies</pre>
<p style="margin:0"><a href="https://example.com/deployment" style="color:#0969da">View deployment</a> · <a href="https://example.com/logs" style="color:#0969da">Build logs</a></p>
<p style="color:#57606a;font-size:12px;border-top:1px solid #d0d7de;padding-top:10px;margin:16px 0 0">You are receiving this because you own this project.</p>
</div>`
function body(name: string, subject: string, preview: string, type: string) {
  if (type === 'newsletter')
    return name === 'Buttondown'
      ? darkNewsletterBody(name, subject, preview)
      : newsletterBody(name, subject, preview)
  if (type === 'report') return reportBody(name, subject, preview)
  if (type === 'deployment') return deploymentBody(name, subject, preview)
  if (type === 'personal')
    return (
      '<p>Hey Paul,</p><p>' +
      preview +
      '</p><p>I’ve put a few notes together so we can pick this up when you have a moment. No rush — let me know what you think.</p><p>Talk soon,<br/>' +
      name.split(' ')[0] +
      '</p>'
    )
  if (type === 'invoice')
    return (
      '<div style="max-width:560px;margin:auto;padding:28px 32px;background:#fff;color:#34343a;border-radius:8px;font-family:Arial,sans-serif"><p style="color:#8a74b6;font-size:13px;font-weight:bold;letter-spacing:2px">' +
      name.toUpperCase() +
      '</p><h2 style="font-size:25px;font-weight:500;margin:36px 0 18px">' +
      subject +
      '</h2><p style="color:#73737c;line-height:1.8">Hi Paul,<br/>' +
      preview +
      '</p></div>'
    )
  return (
    '<p>Hi Paul,</p><p>' +
    preview +
    '</p><p>You can find the full details in your dashboard. If you have any questions, we’re always happy to help.</p><p>Best,<br/>The ' +
    name +
    ' team</p>'
  )
}
function message(accountIndex: number, index: number, bodies = true): Message {
  const entry = catalog[(index + accountIndex * 3) % catalog.length]
  const [name, email, subject, preview, type] = entry
  const account = demoAccounts[accountIndex]
  const date = new Date(referenceTime.getTime() - index * 47 * 60_000 - accountIndex * 13 * 60_000)
  const id = 'message-' + index
  return {
    id,
    accountId: account.id,
    threadId: 'thread-' + index,
    subject,
    from: [{ name, email }],
    to: [{ name: 'Paul', email: account.email }],
    cc: [],
    bcc: [],
    replyTo: [],
    receivedAt: date.toISOString(),
    preview,
    size: 4300,
    hasAttachment: type === 'invoice',
    keywords: {
      ...(index < 3 && accountIndex < 3 ? {} : { $seen: true }),
      ...(index === 2 || index === 10 ? { $flagged: true } : {}),
    },
    mailboxIds: { [index < (stress ? 50_000 : 28) ? 'inbox' : 'archive']: true },
    html: bodies ? body(name, subject, preview, type) : undefined,
    text: preview,
    messageId: [id + '@demo.example'],
    attachments:
      type === 'invoice'
        ? [
            {
              blobId: 'demo-pdf',
              name: 'Invoice-September.pdf',
              type: 'application/pdf',
              size: 84210,
            },
          ]
        : [],
    ...(type === 'newsletter'
      ? { unsubscribe: { url: 'https://example.com/unsubscribe', oneClick: true } }
      : {}),
  }
}
function get(accountIndex: number, index: number, bodies = true): Message | null {
  const key = accountIndex + ':' + index
  return changes.has(key) ? changes.get(key)! : message(accountIndex, index, bodies)
}
function matches(m: Message, q: MailQuery): boolean {
  if (q.mailboxId && !m.mailboxIds[q.mailboxId]) return false
  if (
    !q.mailboxId &&
    ['inbox', 'archive', 'sent', 'drafts', 'junk', 'trash'].includes(q.view) &&
    !m.mailboxIds[q.view]
  )
    return false
  if (q.unread && m.keywords.$seen) return false
  if (q.view === 'starred' && !m.keywords.$flagged) return false
  if (
    q.text &&
    !(m.subject + ' ' + m.preview + ' ' + m.from.map((a) => a.name + ' ' + a.email).join(' '))
      .toLowerCase()
      .includes(q.text.toLowerCase())
  )
    return false
  if (
    q.from &&
    !m.from.some((a) => (a.name + a.email).toLowerCase().includes(q.from!.toLowerCase()))
  )
    return false
  if (q.to && !m.to.some((a) => a.email.toLowerCase().includes(q.to!.toLowerCase()))) return false
  if (q.subject && !m.subject.toLowerCase().includes(q.subject.toLowerCase())) return false
  if (q.hasAttachment && !m.hasAttachment) return false
  if (q.after && m.receivedAt < q.after) return false
  if (q.before && m.receivedAt > q.before) return false
  return true
}
const indexing = (account: Account) => !!account.indexing && !account.indexing.complete
function changed() {
  listeners.forEach((fn) => fn({ type: 'changed' }))
}
/** Accounts whose sample mail is still arriving, newest first, as a first sync brings it in. */
const firstSyncs = new Set<string>()
/** How many of an account's sample messages have arrived: all of them, except during a first sync. */
const arrived = (account: Account) =>
  firstSyncs.has(account.id) && account.indexing
    ? Math.floor((perAccount * account.indexing.indexed) / Math.max(1, account.indexing.total))
    : perAccount
/** Plays a first sync for an account connected from the welcome screen. */
function simulateFirstSync(account: Account) {
  const total = 1_840
  account.indexing = { indexed: 0, total, complete: false }
  firstSyncs.add(account.id)
  const advance = () => {
    const indexed = Math.min(total, (account.indexing?.indexed || 0) + 230)
    if (indexed < total) account.indexing = { indexed, total, complete: false }
    else {
      account.indexing = undefined
      firstSyncs.delete(account.id)
    }
    emitAccounts()
    changed()
    if (account.indexing) setTimeout(advance, 900)
  }
  setTimeout(advance, 1800)
}

/* ——— Account setup: simulated locally, nothing leaves the browser ——— */
const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))
const emitAccounts = () => {
  const accounts = demoAccounts.map((a) => ({ ...a }))
  listeners.forEach((fn) => fn({ type: 'accounts', accounts }))
  return accounts
}
const demoConnections = new Map<string, { config: ConnectionConfig; remember: boolean }>()
const demoFolderChoices = new Map<string, FolderMappings>()
const imapCandidate = (domain: string, provider?: string): DiscoveryCandidate => ({
  protocol: 'imap',
  source: 'autoconfig',
  incoming: { host: 'imap.' + domain, port: 993, security: 'tls', username: '' },
  outgoing: { host: 'smtp.' + domain, port: 465, security: 'tls', username: '' },
  provider,
})
const providerName = (domain: string) => {
  const base = domain.split('.').slice(-2, -1)[0] || domain
  return base[0].toUpperCase() + base.slice(1) + ' Mail'
}
function configFor(account: Account): ConnectionConfig {
  const saved = demoConnections.get(account.connectionId)
  if (saved) return saved.config
  const domain = account.email.split('@')[1]
  if (account.protocol === 'imap') {
    const candidate = imapCandidate(domain) as Extract<DiscoveryCandidate, { protocol: 'imap' }>
    return {
      protocol: 'imap',
      email: account.email,
      incoming: { ...candidate.incoming, username: account.email },
      outgoing: { ...candidate.outgoing, username: account.email },
      outgoingSameCredentials: true,
    }
  }
  return { protocol: 'jmap', serverUrl: 'https://mail.' + domain, username: account.email }
}
const demoFolders = [
  { path: 'INBOX', name: 'Inbox' },
  { path: 'Sent', name: 'Sent' },
  { path: 'Drafts', name: 'Drafts' },
  { path: 'Archive', name: 'Archive' },
  { path: 'Trash', name: 'Trash' },
  { path: 'Receipts', name: 'Receipts' },
  { path: 'Projects/2026', name: '2026' },
]
/** The server flags Sent, Drafts and Trash; Archive is only a guess by name and Junk is missing. */
function folderReview(choices?: FolderMappings): FolderMappingReview {
  const review: FolderMappingReview = {
    folders: [...demoFolders],
    mappings: {
      sent: { path: 'Sent', source: 'server' },
      drafts: { path: 'Drafts', source: 'server' },
      trash: { path: 'Trash', source: 'server' },
      archive: { path: 'Archive', source: 'name' },
    },
  }
  for (const role of folderRoles) {
    const choice = choices?.[role]
    if (choice === undefined) continue
    if (choice?.create && !review.folders.some((f) => f.path === choice.path))
      review.folders.push({ path: choice.path, name: choice.path })
    review.mappings[role] = choice && { path: choice.path, source: 'user' }
  }
  return review
}
const loginError = 'The server rejected the username or password.'
/** A bridge on this computer, such as Proton Mail Bridge, with its own self-signed certificate. */
const bridgeCertificate: CertificateDetails = {
  problem: 'selfSigned',
  sha256:
    '23:E0:DC:41:A3:1A:2F:37:9E:B7:44:2A:84:97:04:8D:D9:14:85:65:0A:04:B8:91:6C:C0:FE:0B:25:9F:E6:AF',
  pem: `-----BEGIN CERTIFICATE-----
MIICBjCCAa2gAwIBAgIUGwUOiqnvorOa3clMVMGq9qxVuBowCgYIKoZIzj0EAwIw
SzELMAkGA1UEBhMCQ0gxEjAQBgNVBAoMCVByb3RvbiBBRzEUMBIGA1UECwwLUHJv
dG9uIE1haWwxEjAQBgNVBAMMCTEyNy4wLjAuMTAeFw0yNjEwMDUxNzMzNTNaFw00
NjA5MzAxNzMzNTNaMEsxCzAJBgNVBAYTAkNIMRIwEAYDVQQKDAlQcm90b24gQUcx
FDASBgNVBAsMC1Byb3RvbiBNYWlsMRIwEAYDVQQDDAkxMjcuMC4wLjEwWTATBgcq
hkjOPQIBBggqhkjOPQMBBwNCAASnJ9hy5EFDQvHbvnMr1RyGWIVhdeXR/jJ9aSgJ
XaUjsEKa93YrzrBmr/Ij/HV8FtYlnzK1mWECVM6iugkLfiDTo28wbTAdBgNVHQ4E
FgQUJ/Wq8taq+JxuQMQGFv1aaoiG6zEwHwYDVR0jBBgwFoAUJ/Wq8taq+JxuQMQG
Fv1aaoiG6zEwDwYDVR0TAQH/BAUwAwEB/zAaBgNVHREEEzARggkxMjcuMC4wLjGH
BH8AAAEwCgYIKoZIzj0EAwIDRwAwRAIgPRE48rZJg/eFRQWbbTuRVOWuj+JtTFZl
Wukj+PB9ujECIGbrTLztJ8IYOx2o01W6jV1gbx5aIpiMBXiDMnZ6eJjH
-----END CERTIFICATE-----
`,
  subject: '127.0.0.1',
  issuer: 'Proton AG',
  names: ['127.0.0.1'],
  validFrom: '2026-10-05T17:33:53.000Z',
  validTo: '2046-09-30T17:33:53.000Z',
}
/** Demo only: a local server is refused until its certificate is trusted. */
function untrustedBridge(server: ServerSettings): ConnectionCheck | undefined {
  if (!/^(localhost|127\.0\.0\.1)$/.test(server.host)) return undefined
  if (server.certificate?.sha256 === bridgeCertificate.sha256) return undefined
  return {
    ok: false,
    error: `The certificate of ${server.host} couldn't be verified, so the connection was stopped before signing in.`,
    certificate: bridgeCertificate,
  }
}
/*
 * Demo only: Microsoft sign-in without Microsoft. The address decides what happens:
 * “imapoff@…” has IMAP switched off until the second check, “nosmtp@…” sends another way,
 * “other@…” gets signed in as a different account, “waiting@…” stays in the browser until the
 * sign-in is cancelled, and “approval@contoso.test” needs an administrator's approval.
 */
const demoSignIns = new Map<
  string,
  { email: string; cancel: () => void; result: Promise<MicrosoftSignInResult> }
>()
const demoGrants = new Map<string, { email: string; checks: number }>()
const demoMicrosoft = (config: ConnectionConfig) =>
  config.protocol === 'imap' && isMicrosoftMailHost(config.incoming.host)
function demoMicrosoftSignIn(address: string) {
  const id = crypto.randomUUID()
  const email = address.trim().toLowerCase()
  let cancel = () => {}
  const result = new Promise<MicrosoftSignInResult>((resolve) => {
    const timer = setTimeout(() => {
      if (/^waiting@/.test(email)) return
      // What Microsoft's “Need admin approval” page really sends: no reason at all.
      if (/^approval@/.test(email))
        return resolve({
          ok: false,
          reason: 'sentBack',
          message: 'Microsoft sent you back without signing in.',
        })
      const grant = crypto.randomUUID()
      const signedInAs = /^other@/.test(email) ? email.replace(/^other@/, 'someone.else@') : email
      demoGrants.set(grant, { email: signedInAs, checks: 0 })
      resolve({ ok: true, grant, email: signedInAs, personal: !/contoso\.test$/.test(email) })
    }, 2200)
    cancel = () => {
      clearTimeout(timer)
      resolve({ ok: false, reason: 'cancelled', message: 'Microsoft sign-in was cancelled.' })
    }
  })
  demoSignIns.set(id, { email, cancel, result })
  return { id, url: 'https://login.microsoftonline.com/' }
}
function demoMicrosoftTest(input: ConnectInput): ConnectionTest {
  const grant = input.microsoft?.grant ? demoGrants.get(input.microsoft.grant) : undefined
  const email = input.config.protocol === 'imap' ? input.config.email : ''
  const personal = !/contoso\.test$/.test(email)
  if (grant) grant.checks++
  if (/^imapoff@/.test(email) && (!grant || grant.checks < 2))
    return {
      incoming: {
        ok: false,
        error:
          'Microsoft accepted the sign-in, but IMAP is switched off for this mailbox. Turn on “Let devices and apps use IMAP” in Outlook’s settings. For a work or school account, ask your administrator.',
        fix: personal ? 'outlookImap' : 'microsoftImapAdmin',
      },
      outgoing: { ok: true },
    }
  return {
    incoming: { ok: true },
    outgoing: /^nosmtp@/.test(email)
      ? { ok: true, note: 'Sends another way: Microsoft has switched off SMTP here' }
      : { ok: true },
    // Outlook marks its special folders itself, so nothing is left to confirm.
    folders: {
      folders: ['Inbox', 'Sent', 'Drafts', 'Archive', 'Junk', 'Deleted'].map((name) => ({
        path: name,
        name,
      })),
      mappings: {
        sent: { path: 'Sent', source: 'server' },
        drafts: { path: 'Drafts', source: 'server' },
        archive: { path: 'Archive', source: 'server' },
        junk: { path: 'Junk', source: 'server' },
        trash: { path: 'Deleted', source: 'server' },
      },
    },
  }
}
function demoTest(input: ConnectInput): ConnectionTest {
  if (input.microsoft) return demoMicrosoftTest(input)
  const google = input.config.protocol === 'imap' && isGoogleMailHost(input.config.incoming.host)
  const incoming =
    (input.config.protocol === 'imap' && untrustedBridge(input.config.incoming)) ||
    (input.password === 'wrong'
      ? {
          ok: false,
          // Google answers a regular password like this once 2-Step Verification is on.
          error: google ? googleLoginError('Application-specific password required') : loginError,
        }
      : { ok: true })
  if (input.config.protocol === 'jmap') return { incoming }
  const outgoingPassword = input.config.outgoingSameCredentials
    ? input.password
    : input.outgoingPassword
  const outgoing =
    untrustedBridge(input.config.outgoing) ||
    (outgoingPassword === 'nosmtp' || outgoingPassword === 'wrong'
      ? {
          ok: false,
          error: isGoogleMailHost(input.config.outgoing.host)
            ? googleLoginError('Application-specific password required', true)
            : 'The outgoing server rejected the username or password.',
        }
      : { ok: true })
  return { incoming, outgoing, ...(incoming.ok ? { folders: folderReview() } : {}) }
}

/* ——— Sending status: one example of each state that needs attention ——— */
const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString()
const submissionDrafts = new Map<string, Draft>()
function sampleDraft(
  accountIndex: number,
  subject: string,
  to: Message['to'],
  text: string,
): Draft {
  return {
    id: crypto.randomUUID(),
    accountId: demoAccounts[accountIndex].id,
    identityId: 'identity',
    to,
    cc: [],
    bcc: [],
    subject,
    html: '<p>' + text + '</p>',
    text,
    attachments: [],
    updatedAt: new Date().toISOString(),
    status: 'sent',
  }
}
let submissions: SubmissionSummary[] = (() => {
  // A first launch has sent nothing yet.
  if (welcome) return []
  const filed = sampleDraft(
    0,
    'Quarterly figures',
    [{ name: 'Maya Chen', email: 'maya.chen@gmail.com' }],
    'Here are the figures we talked about.',
  )
  const partial = sampleDraft(
    1,
    'Studio schedule for October',
    [
      { name: 'Lena Weber', email: 'lena.weber@fastmail.com' },
      { name: 'Jonas', email: 'jonas@studio-archive.example' },
    ],
    'The October schedule is attached. Let me know if anything clashes.',
  )
  const uncertain = sampleDraft(
    2,
    'Re: Final files',
    [{ name: 'Daniel Fischer', email: 'daniel.fischer@outlook.com' }],
    'Thanks, everything arrived. I’ll send feedback tomorrow.',
  )
  for (const draft of [filed, partial, uncertain]) submissionDrafts.set(draft.id, draft)
  return [
    {
      draftId: filed.id,
      accountId: filed.accountId,
      subject: filed.subject,
      at: minutesAgo(18),
      state: 'sent',
      sentCopy: 'failed',
      error: 'The Sent folder is over its storage quota.',
    },
    {
      draftId: partial.id,
      accountId: partial.accountId,
      subject: partial.subject,
      at: minutesAgo(42),
      state: 'partial',
      rejected: [{ name: 'Jonas', email: 'jonas@studio-archive.example' }],
    },
    {
      draftId: uncertain.id,
      accountId: uncertain.accountId,
      subject: uncertain.subject,
      at: minutesAgo(95),
      state: 'uncertain',
    },
  ]
})()
// Messages in their undo window, as the desktop service keeps them.
const held = new Map<
  string,
  { send: HeldSend; status: Draft['status']; timer: ReturnType<typeof setTimeout> }
>()
const emitHeld = () =>
  listeners.forEach((fn) => fn({ type: 'held', held: [...held.values()].map((h) => h.send) }))
async function releaseHeld(draftId: string) {
  const entry = held.get(draftId)
  if (!entry) return
  clearTimeout(entry.timer)
  held.delete(draftId)
  emitHeld()
  const draft = drafts.get(draftId)
  if (!draft) return
  const finished = {
    type: 'sendFinished' as const,
    draftId,
    accountId: draft.accountId,
    subject: draft.subject,
  }
  try {
    const result = await demoAPI.send({ ...draft, status: entry.status })
    listeners.forEach((fn) => fn({ ...finished, result }))
  } catch (error) {
    listeners.forEach((fn) => fn({ ...finished, error: friendlyError(error) }))
  }
}
const emitSubmissions = () =>
  listeners.forEach((fn) => fn({ type: 'submissions', submissions: [...submissions] }))
const submissionFor = (draftId: string) => {
  const found = submissions.find((s) => s.draftId === draftId)
  if (!found) throw new Error('This send is no longer tracked.')
  return found
}

/* ——— Server drafts: a synced reply is filed in its conversation, as a real server does ——— */
const serverDrafts = new Map<string, Message>()
const threadDrafts = (accountId: string, threadId: string) =>
  [...serverDrafts.values()]
    .filter((m) => m.accountId === accountId && m.threadId === threadId)
    .sort((a, b) => a.receivedAt.localeCompare(b.receivedAt))
/** A list entry for a sample message, with any drafts filed in its conversation. */
/** Codes and links as the providers would find them in these samples. */
const demoAuth: Record<string, AuthValue> = {
  'notifications@openrouter.ai': { type: 'code', value: '813718' },
  'notifications@linear.app': {
    type: 'link',
    value: 'https://linear.app/auth/magic-link/3f9c2a7e',
    action: 'signIn',
  },
}
const withAuth = (m: Message): Message => {
  const candidate = demoAuth[m.from[0]?.email]
  return candidate ? { ...m, authCandidate: candidate } : m
}
function listed(accountId: string, original: Message) {
  const m = secured(original)
  const messages = [m, ...threadDrafts(accountId, m.threadId)]
  const candidate = demoAuth[m.from[0]?.email]
  // Display the matching message, as the providers do, even when a draft is newer.
  return {
    ...conversationFromMessages(accountId, m.threadId, messages),
    subject: m.subject,
    preview: m.preview,
    receivedAt: m.receivedAt,
    count: messages.length,
    auth: { messageId: m.id, ...(candidate ? { candidate } : {}) },
  }
}
function fileDraft(draft: Draft): Draft {
  if (!draft.replyThreadId) return draft
  const id = draft.serverId || 'draft-' + draft.id
  const account = demoAccounts.find((a) => a.id === draft.accountId)!
  serverDrafts.set(id, {
    id,
    accountId: account.id,
    threadId: draft.replyThreadId,
    subject: draft.subject,
    from: [{ name: account.senderName || 'Paul', email: account.email }],
    to: draft.to,
    cc: draft.cc,
    bcc: draft.bcc,
    replyTo: [],
    receivedAt: draft.updatedAt,
    preview: draft.text.replace(/\s+/g, ' ').trim().slice(0, 140),
    size: draft.text.length,
    hasAttachment: draft.attachments.length > 0,
    keywords: { $draft: true, $seen: true },
    mailboxIds: { drafts: true },
    html: draft.html,
    text: draft.text,
    messageId: [id + '@demo.example'],
    inReplyTo: draft.inReplyTo,
    references: draft.references,
  })
  return { ...draft, serverId: id }
}
const unfileDraft = (draft: Draft | undefined) => {
  if (draft) serverDrafts.delete(draft.serverId || 'draft-' + draft.id)
}
// One reply waits unsent in Maya's conversation, to show how a draft reads in a thread.
if (!welcome) {
  const original = message(
    0,
    catalog.findIndex(([, email]) => email === 'maya.chen@gmail.com'),
  )
  const sender = original.from[0]
  const reply =
    'Agreed, the quieter direction is the one. I’ll tidy up the explorations and send them over on Thursday.'
  const attribution =
    'On ' + longDate(original.receivedAt) + ', ' + sender.name + ' <' + sender.email + '> wrote:'
  const draft = fileDraft({
    // Stable, so the cached draft list restored on reload still matches the thread.
    id: 'b6f1d2a4-7c3e-4f8a-9d2b-5e6c7a8b9c0d',
    accountId: original.accountId,
    identityId: 'identity',
    to: original.from,
    cc: [],
    bcc: [],
    subject: 'Re: ' + original.subject,
    html:
      '<p>Hi Maya,</p><p>' +
      reply +
      '</p><p>Paul</p><p>' +
      attribution.replace('<', '&lt;').replace('>', '&gt;') +
      '</p><blockquote>' +
      original.html +
      '</blockquote>',
    text: 'Hi Maya,\n\n' + reply + '\n\nPaul\n\n' + attribution + '\n> ' + original.preview,
    encryption: 'encrypt',
    encryptionRequired: true,
    attachments: [],
    updatedAt: new Date(referenceTime.getTime() - 20 * 60_000).toISOString(),
    status: 'synced',
    inReplyTo: original.messageId,
    references: original.messageId,
    replyThreadId: original.threadId,
  })
  drafts.set(draft.id, draft)
}
/* ——— Encryption: sample keys and states only; nothing is encrypted in the browser ——— */
const sampleFingerprint = (seed: string) => {
  let hash = 2166136261
  let hex = ''
  for (let round = 0; hex.length < 40; round++)
    for (const char of seed + round) {
      hash = Math.imul(hash ^ char.charCodeAt(0), 16777619) >>> 0
      hex += (hash & 15).toString(16)
    }
  return hex.slice(0, 40)
}
const sampleKey = (
  email: string,
  seed: string,
  patch: Partial<EncryptionKeySummary> = {},
): EncryptionKeySummary => ({
  email,
  fingerprint: sampleFingerprint(seed),
  sources: ['autocrypt'],
  confirmed: false,
  accepted: true,
  usable: true,
  publicKey: '',
  ...patch,
})
const encryption: EncryptionStatus = {
  vault: 'unlocked',
  protection: 'os',
  identities: [
    {
      accountId: accountKey('demo-0', 'mail'),
      identityId: 'identity',
      email: emails[0],
      fingerprint: sampleFingerprint('personal'),
      enabled: true,
      prefer: true,
    },
  ],
  keys: [
    sampleKey(emails[0], 'personal', {
      sources: ['own'],
      confirmed: true,
      backup: 'needed',
    }),
    sampleKey('maya.chen@gmail.com', 'maya', { sources: ['wkd', 'autocrypt'] }),
    sampleKey('lena.weber@fastmail.com', 'lena', { confirmed: true }),
    sampleKey('daniel.fischer@outlook.com', 'daniel', { confirmed: true }),
    sampleKey('daniel.fischer@outlook.com', 'daniel-new', { accepted: false }),
  ],
}
// A first launch has no keys yet.
if (welcome) Object.assign(encryption, { vault: 'absent', identities: [], keys: [] })
/** Contacts whose sample mail says they prefer encryption. */
const prefersEncryption = new Set(['maya.chen@gmail.com'])
/** Contacts whose key in use was removed, so the next one must be chosen. */
const needsReview = new Set<string>()
const encryptionState = (): EncryptionStatus => structuredClone(encryption)
const emitEncryption = (locked: boolean) =>
  listeners.forEach((fn) => fn({ type: 'encryption', locked }))
const identityEmail = (accountId: string, identityId: string) => {
  const account = demoAccounts.find((a) => a.id === accountId)!
  return (
    identityId === 'identity'
      ? account.email
      : account.aliases?.find((alias) => alias.id === identityId)?.email || account.email
  ).toLowerCase()
}
const installKey = (accountId: string, identityId: string, source: 'own' | 'import') => {
  const email = identityEmail(accountId, identityId)
  const current = encryption.identities.find(
    (i) => i.accountId === accountId && i.identityId === identityId,
  )
  for (const key of encryption.keys)
    if (key.email === email) {
      key.accepted = false
      key.retired = true
    }
  const key = sampleKey(email, email + Date.now(), {
    sources: [source],
    confirmed: true,
    backup: 'needed',
  })
  encryption.keys.push(key)
  encryption.identities = encryption.identities.filter((i) => i !== current)
  encryption.identities.push({
    accountId,
    identityId,
    email,
    fingerprint: key.fingerprint,
    enabled: true,
    prefer: current?.prefer ?? false,
  })
  if (encryption.vault === 'absent') {
    encryption.vault = 'unlocked'
    encryption.protection = 'password'
  }
}
const requireUnlocked = () => {
  if (encryption.vault !== 'unlocked') throw new Error('Unlock the encryption vault first.')
}
function readiness(
  accountId: string,
  identityId: string,
  addresses: string[],
): EncryptionReadiness {
  const own = encryption.identities.find(
    (i) => i.accountId === accountId && i.identityId === identityId,
  )
  const emails = [...new Set(addresses.map((a) => a.trim().toLowerCase()))]
  if (!own?.enabled)
    return {
      senderReady: false,
      recommend: false,
      recipients: emails.map((email) => ({
        email,
        status: 'missing',
        confirmed: false,
        prefers: false,
      })),
    }
  const ownKey = encryption.keys.find((k) => k.fingerprint === own.fingerprint)
  const senderReady = !!ownKey?.usable && encryption.vault === 'unlocked'
  const recipients = emails.map((email): RecipientReadiness => {
    const keys = encryption.keys.filter((k) => k.email === email && !k.retired)
    const usable = keys.filter((k) => k.usable)
    let key = keys.find((k) => k.accepted)
    let status: RecipientReadiness['status'] = 'missing'
    if (key)
      status = usable.some((k) => k !== key)
        ? 'changed'
        : key.usable
          ? 'ready'
          : (key.problem as 'revoked') || 'unusable'
    else if (usable.length > 1) status = 'conflict'
    else if (usable.length && needsReview.has(email)) status = 'changed'
    else if (usable.length === 1) {
      key = usable[0]
      key.accepted = true
      status = 'ready'
    }
    return {
      email,
      status,
      fingerprint: key?.fingerprint,
      confirmed: !!key?.confirmed,
      prefers: email === own.email ? own.prefer : prefersEncryption.has(email),
    }
  })
  return {
    senderReady,
    recipients,
    recommend:
      senderReady &&
      own.prefer &&
      !!recipients.length &&
      recipients.every((r) => r.status === 'ready' && r.prefers),
  }
}
/** Sample mail from Maya is encrypted and Lena's is signed, so the reader can show both. */
function secured(m: Message): Message {
  const sender = m.from[0]?.email
  const key = encryption.keys.find((k) => k.email === sender && k.accepted)
  if (sender === 'maya.chen@gmail.com') {
    if (encryption.vault !== 'unlocked')
      return {
        ...m,
        html: '',
        text: '',
        preview: '',
        attachments: [],
        security: { encrypted: true, state: 'locked', signature: 'unknown', confirmed: false },
      }
    return {
      ...m,
      preview: '',
      security: {
        encrypted: true,
        state: 'decrypted',
        signature: 'valid',
        fingerprint: key?.fingerprint,
        confirmed: !!key?.confirmed,
      },
    }
  }
  if (sender === 'lena.weber@fastmail.com')
    return {
      ...m,
      security: {
        encrypted: false,
        state: 'signed',
        signature: 'valid',
        fingerprint: key?.fingerprint,
        confirmed: !!key?.confirmed,
      },
    }
  return m
}
const copyOf = (source: Draft, patch: Partial<Draft>): Draft => ({
  ...source,
  id: crypto.randomUUID(),
  status: 'local',
  updatedAt: new Date().toISOString(),
  ...patch,
})
export const demoAPI: DesktopMailAPI = {
  startupStatus: async () => ({
    supported: false,
    enabled: false,
    startMinimized: true,
    requiresApproval: false,
  }),
  setStartup: async () => ({
    supported: false,
    enabled: false,
    startMinimized: true,
    requiresApproval: false,
  }),
  updateStatus: async () => ({ phase: 'idle' }),
  encryptionStatus: async () => encryptionState(),
  setupEncryption: async ({ accountId, identityId, action, password }) => {
    await pause(action === 'create' || action === 'replace' ? 1200 : 500)
    const email = identityEmail(accountId, identityId)
    if (encryption.vault === 'absent' && (!password || password.length < 10))
      throw new Error(
        'Use a vault password of at least 10 characters when secure OS storage is unavailable.',
      )
    if (action === 'create' && encryption.keys.some((k) => k.email === email))
      throw new Error(
        'An existing key was discovered for this address. Import its private key instead of generating a replacement.',
      )
    // The desktop app asks for a key file here; the demo imports a sample key instead.
    if (action === 'historical')
      encryption.keys.push(
        sampleKey(email, email + 'older' + Date.now(), {
          sources: ['import'],
          accepted: false,
          retired: true,
          backup: 'needed',
        }),
      )
    else installKey(accountId, identityId, action === 'create' ? 'own' : 'import')
    return encryptionState()
  },
  setEncryptionPreference: async (accountId, identityId, enabled, prefer) => {
    const own = encryption.identities.find(
      (i) => i.accountId === accountId && i.identityId === identityId,
    )
    if (!own) throw new Error('Create or import a key for this identity first.')
    own.enabled = enabled
    own.prefer = enabled && prefer
    return encryptionState()
  },
  exportEncryptionKey: async (fingerprint, kind, password) => {
    if (kind === 'public') return
    requireUnlocked()
    if ((password || '').length < 10)
      throw new Error('Use a backup password of at least 10 characters.')
    await pause(500)
    for (const key of encryption.keys) if (key.fingerprint === fingerprint) key.backup = 'done'
  },
  revokeEncryptionKey: async (fingerprint) => {
    requireUnlocked()
    for (const key of encryption.keys)
      if (key.fingerprint === fingerprint)
        Object.assign(key, { usable: false, problem: 'revoked', retired: true })
    for (const own of encryption.identities)
      if (own.fingerprint === fingerprint) Object.assign(own, { enabled: false, prefer: false })
    return encryptionState()
  },
  postponeEncryptionBackup: async (fingerprint) => {
    for (const key of encryption.keys) if (key.fingerprint === fingerprint) key.backup = 'postponed'
    return encryptionState()
  },
  discoverEncryptionKeys: async (email) => {
    await pause(450)
    return structuredClone(encryption.keys.filter((k) => k.email === email.toLowerCase()))
  },
  acceptEncryptionKey: async (email, fingerprint, confirmed) => {
    const keys = encryption.keys.filter((k) => k.email === email.toLowerCase())
    const selected = keys.find((k) => k.fingerprint === fingerprint)
    if (!selected) throw new Error('Choose a discovered key for this address.')
    for (const key of keys) {
      key.accepted = key === selected
      if (key !== selected) key.retired = true
    }
    selected.confirmed = confirmed
    selected.retired = false
    needsReview.delete(selected.email)
    return encryptionState()
  },
  // Nothing is parsed in the browser: any key block stands for a sample key for this contact.
  readEncryptionKeys: async (email, data) => {
    await pause(300)
    const text = typeof data === 'string' ? data : new TextDecoder().decode(data)
    if (!text.includes('-----BEGIN PGP PUBLIC KEY BLOCK-----'))
      throw new Error(
        'This doesn’t contain a public key. Choose a public key file, or copy the whole block from BEGIN to END.',
      )
    return [
      {
        fingerprint: sampleFingerprint(email.toLowerCase() + 'added'),
        name: 'Sample contact',
        created: '2025-12-04T12:00:00.000Z',
        expires: '2030-12-03T12:00:00.000Z',
        usable: true,
      },
    ]
  },
  addEncryptionKey: async (address, _data, fingerprint, confirmed) => {
    const email = address.toLowerCase()
    let key = encryption.keys.find((k) => k.email === email && k.fingerprint === fingerprint)
    if (key) key.sources = [...new Set([...key.sources, 'manual' as const])]
    else {
      key = sampleKey(email, email + 'added', { sources: ['manual'] })
      encryption.keys.push(key)
    }
    return demoAPI.acceptEncryptionKey(email, fingerprint, confirmed || key.confirmed)
  },
  removeEncryptionKey: async (address, fingerprint) => {
    const email = address.toLowerCase()
    const key = encryption.keys.find((k) => k.email === email && k.fingerprint === fingerprint)
    encryption.keys = encryption.keys.filter((k) => k !== key)
    if (key?.accepted) {
      needsReview.add(email)
      for (const other of encryption.keys) if (other.email === email) other.retired = false
    }
    return encryptionState()
  },
  encryptionReadiness: async (accountId, identityId, recipients) => {
    await pause(300)
    return readiness(accountId, identityId, recipients)
  },
  unlockEncryption: async (password) => {
    await pause(300)
    if (encryption.protection === 'password' && !password)
      throw new Error('Enter the vault password.')
    encryption.vault = 'unlocked'
    emitEncryption(false)
    return encryptionState()
  },
  lockEncryption: async () => {
    encryption.vault = 'locked'
    emitEncryption(true)
  },
  transferEncryption: async ({ accountId, identityId, action }) => {
    await pause(500)
    if (action === 'export') {
      requireUnlocked()
      return {
        code: Array.from({ length: 9 }, () =>
          String(Math.floor(Math.random() * 10000)).padStart(4, '0'),
        ).join('-'),
      }
    }
    installKey(accountId, identityId, 'import')
    return {}
  },
  bootstrap: async () => ({
    // A copy, as the desktop app's would be: the cache must be able to tell when accounts change.
    accounts: demoAccounts.map((a) => ({ ...a })),
    settings,
    secureStorage: false,
    demo: true,
    version:
      typeof window !== 'undefined' && window.mail
        ? (await window.mail.bootstrap()).version
        : packagedVersion,
  }),
  discover: async (email) => {
    await pause(700)
    const address = email.trim().toLowerCase()
    const domain = address.split('@')[1] || ''
    // Try “@fastmail.com” for JMAP, “@nothing.test” for no result, “@gmail.com” for Gmail,
    // “@workspace.test” for a Google Workspace domain, “@outlook.com” or “@hotmail.com” for
    // Microsoft sign-in, “@contoso.test” for Microsoft 365, anything else for IMAP.
    const microsoft = /(^|\.)(outlook|hotmail|live|msn)\.[a-z.]+$/.test(domain)
      ? ('personal' as const)
      : /(^|\.)contoso\.test$/.test(domain)
        ? ('work' as const)
        : undefined
    const candidates: DiscoveryCandidate[] = microsoft
      ? [microsoftCandidate(address, 'mx', microsoft)]
      : isGmailAddress(address)
        ? [
            // What gmail.com publishes in its SRV records.
            {
              protocol: 'imap',
              source: 'imap-srv',
              incoming: { host: 'imap.gmail.com', port: 993, security: 'tls', username: '' },
              outgoing: { host: 'smtp.gmail.com', port: 587, security: 'starttls', username: '' },
            },
          ]
        : /(^|\.)workspace\.test$/.test(domain)
          ? [googleCandidate(address, 'mx')]
          : /(^|\.)(fastmail\.com|jmap\.test)$/.test(domain)
            ? [
                {
                  protocol: 'jmap',
                  source: 'jmap-well-known',
                  serverUrl: 'https://api.' + domain + '/jmap/session',
                  username: address,
                },
                imapCandidate(domain, 'Fastmail'),
              ]
            : /(^|\.)nothing\.test$/.test(domain)
              ? []
              : [imapCandidate(domain, providerName(domain))]
    return {
      email: address,
      domain,
      candidates: candidates.map((c) =>
        c.protocol === 'imap'
          ? {
              ...c,
              incoming: { ...c.incoming, username: address },
              outgoing: { ...c.outgoing, username: address },
            }
          : c,
      ),
    }
  },
  startMicrosoftSignIn: async (email) => {
    await pause(300)
    return demoMicrosoftSignIn(email)
  },
  finishMicrosoftSignIn: async (id) =>
    demoSignIns.get(id)?.result ?? {
      ok: false,
      reason: 'failed',
      message: 'This sign-in is no longer waiting. Start it again.',
    },
  cancelMicrosoftSignIn: async (id) => demoSignIns.get(id)?.cancel(),
  testConnection: async (input) => {
    await pause(900)
    return demoTest(input)
  },
  connect: async (input) => {
    await pause(600)
    const test = demoTest(input)
    if (!test.incoming.ok) throw new Error(test.incoming.error)
    if (test.outgoing && !test.outgoing.ok) throw new Error(test.outgoing.error)
    const email = input.config.protocol === 'imap' ? input.config.email : input.config.username
    const existing = demoAccounts.find((a) => a.connectionId === input.connectionId)
    // Demo only: the account is added in memory and shows the same sample mail as the others.
    const account: Account = existing || {
      id: accountKey('demo-added-' + demoAccounts.length, 'mail'),
      connectionId: 'demo-added-' + demoAccounts.length,
      remoteId: 'mail',
      name: '',
      email,
      color: nextAccountColor(demoAccounts.map((a) => a.color)),
      status: 'connected',
    }
    Object.assign(account, {
      // As the desktop app names an account that was given no label.
      name: input.name.trim() || existing?.name || email,
      senderName: input.senderName?.trim() || undefined,
      protocol: input.config.protocol,
      status: 'connected',
      error: undefined,
      outgoingError: undefined,
      sessionOnly: !input.remember,
    })
    if (!existing) demoAccounts.push(account)
    if (!existing && welcome && demoAccounts.length === 1) simulateFirstSync(account)
    demoConnections.set(account.connectionId, { config: input.config, remember: input.remember })
    if (input.folders) demoFolderChoices.set(account.id, input.folders)
    return emitAccounts()
  },
  connectionSettings: async (connectionId) => {
    const account = demoAccounts.find((a) => a.connectionId === connectionId)
    if (!account) throw new Error('This connection no longer exists.')
    return {
      connectionId,
      name: account.name,
      config: configFor(account),
      remember: demoConnections.get(connectionId)?.remember ?? !account.sessionOnly,
      folders: demoFolderChoices.get(account.id),
      // A demo Microsoft account keeps its sign-in, as a remembered one does.
      ...(demoMicrosoft(configFor(account)) ? { microsoft: true } : {}),
    }
  },
  folderMappings: async (accountId) => {
    const account = demoAccounts.find((a) => a.id === accountId)
    if (account?.protocol !== 'imap') throw new Error('This account manages its folders itself.')
    await pause(300)
    return folderReview(demoFolderChoices.get(accountId))
  },
  setFolderMappings: async (accountId, mappings) => {
    await pause(300)
    demoFolderChoices.set(accountId, { ...demoFolderChoices.get(accountId), ...mappings })
    return folderReview(demoFolderChoices.get(accountId))
  },
  disconnect: async () => {},
  reconnect: async () => {},
  updateAccount: async (accountId, appearance) => {
    const account = demoAccounts.find((a) => a.id === accountId)
    if (!account) throw new Error('Account not found.')
    account.seed = appearance.seed
    account.image = appearance.image
    const accounts = demoAccounts.map((a) => ({ ...a }))
    listeners.forEach((fn) => fn({ type: 'accounts', accounts }))
    return accounts
  },
  updateAccountDetails: async (accountId, details) => {
    const account = demoAccounts.find((a) => a.id === accountId)
    if (!account) throw new Error('Account not found.')
    account.name = details.name.trim() || account.name
    account.senderName = details.senderName.trim() || undefined
    const accounts = demoAccounts.map((a) => ({ ...a }))
    listeners.forEach((fn) => fn({ type: 'accounts', accounts }))
    return accounts
  },
  setAliases: async (accountId, aliases) => {
    const account = demoAccounts.find((a) => a.id === accountId)
    if (!account) throw new Error('Account not found.')
    account.aliases = aliases.map((alias) => ({ ...alias, id: alias.id || crypto.randomUUID() }))
    const accounts = demoAccounts.map((a) => ({ ...a }))
    listeners.forEach((fn) => fn({ type: 'accounts', accounts }))
    return accounts
  },
  mailboxes: async (accountId) => {
    if (!folders.has(accountId))
      folders.set(
        accountId,
        [
          ...['inbox', 'archive', 'sent', 'drafts', 'junk', 'trash', 'Receipts', 'Projects'],
          ...['Archive/2025', 'Receipts/2026', 'Receipts/2025', 'Family', 'Projects/Website'],
          ...['Projects/Website/Launch', 'Projects/App', 'Projects/Website/Feedback'],
        ].map((path, i) => {
          const at = path.lastIndexOf('/')
          const name = path.slice(at + 1)
          const parent = path.slice(0, Math.max(at, 0))
          return {
            id: path,
            name: name[0].toUpperCase() + name.slice(1),
            accountId,
            parentId: (parent === 'Archive' ? 'archive' : parent) || null,
            role: i < 6 ? name : null,
            unreadEmails: i === 0 ? 3 : 0,
            totalEmails: i === 0 ? perAccount : i === 3 ? 0 : 8,
            rights,
          }
        }),
      )
    const accountIndex = demoAccounts.findIndex((a) => a.id === accountId)
    let unreadCount = accountIndex < 3 ? 3 : 0
    for (const [key, current] of changes) {
      const [changedAccount, index] = key.split(':').map(Number)
      if (changedAccount !== accountIndex) continue
      unreadCount -= Number(accountIndex < 3 && index < 3)
      unreadCount += Number(!!current?.mailboxIds.inbox && !current.keywords.$seen)
    }
    return folders
      .get(accountId)!
      .map((box) => (box.role === 'inbox' ? { ...box, unreadEmails: unreadCount } : box))
  },
  identities: async (id) => {
    const account = demoAccounts.find((a) => a.id === id)!
    const name = account.senderName || 'Paul'
    return [
      { id: 'identity', accountId: id, name, email: account.email },
      ...(account.aliases || []).map((alias) => ({
        id: alias.id,
        accountId: id,
        name: alias.name || name,
        email: alias.email,
      })),
    ]
  },
  query: async (query, cursor) => {
    const pages = demoAccounts.flatMap((account, accountIndex) => {
      if (
        (query.accountId && query.accountId !== account.id) ||
        (cursor && !(account.id in cursor))
      )
        return []
      const position = cursor?.[account.id] || 0
      if (
        stress &&
        ['inbox', 'all'].includes(query.view) &&
        !Object.entries(query).some(
          ([key, value]) => !['view', 'accountId'].includes(key) && value !== undefined,
        )
      ) {
        const removed = [...changes]
          .filter(([key, m]) => key.startsWith(accountIndex + ':') && (!m || !matches(m, query)))
          .map(([key]) => Number(key.split(':')[1]))
          .sort((a, b) => a - b)
        let index = position
        for (const excluded of removed) if (excluded <= index) index++
        const omitted = new Set(removed),
          items = []
        while (index < perAccount && items.length < 50) {
          const current = index++
          if (omitted.has(current)) continue
          const m = get(accountIndex, current, false)
          if (m) items.push(conversationFromMessages(account.id, m.threadId, [m]))
        }
        const total = perAccount - removed.length
        return [
          {
            accountId: account.id,
            position,
            page: {
              items,
              total,
              next: position + 50 < total ? position + 50 : undefined,
              incomplete: indexing(account),
            },
          },
        ]
      }
      const selected: Message[] = []
      let total = 0
      for (let index = 0; index < arrived(account); index++) {
        const m = get(accountIndex, index, false)
        if (!m || !matches(m, query)) continue
        if (total >= position && selected.length < 50) selected.push(m)
        total++
      }
      return [
        {
          accountId: account.id,
          position,
          page: {
            items: selected.map((m) => listed(account.id, m)),
            total,
            next: position + 50 < total ? position + 50 : undefined,
            incomplete: indexing(account),
          },
        },
      ]
    })
    return mergePages(pages, 50)
  },
  conversation: async (accountId, threadId) => {
    const accountIndex = demoAccounts.findIndex((a) => a.id === accountId)
    const m = get(accountIndex, Number(threadId.replace('thread-', '')))
    if (!m) throw new Error('Conversation not found.')
    return [withAuth(secured(m)), ...threadDrafts(accountId, threadId)]
  },
  mutate: async (input) => {
    const saved: [string, Message | null | undefined][] = []
    for (const target of input.targets) {
      const accountIndex = demoAccounts.findIndex((a) => a.id === target.accountId),
        index = Number(target.threadId.replace('thread-', ''))
      const key = accountIndex + ':' + index,
        m = get(accountIndex, index)
      if (!m) continue
      saved.push([key, changes.get(key)])
      const next = structuredClone(m)
      if (input.action === 'read') next.keywords.$seen = true
      if (input.action === 'unread') delete next.keywords.$seen
      if (input.action === 'star') next.keywords.$flagged = true
      if (input.action === 'unstar') delete next.keywords.$flagged
      const destination = (
        {
          archive: 'archive',
          trash: 'trash',
          spam: 'junk',
          restore: 'inbox',
          notSpam: 'inbox',
          move: input.mailboxId,
        } as Record<string, string | undefined>
      )[input.action]
      if (destination) next.mailboxIds = { [destination]: true }
      changes.set(key, input.action === 'destroy' ? null : next)
    }
    changed()
    // Like the desktop service, a permanent deletion has nothing to undo.
    if (input.action === 'destroy') return { changed: saved.length, failures: [] }
    const undoId = crypto.randomUUID()
    undoStack.set(undoId, saved)
    return { changed: saved.length, failures: [], undoId }
  },
  mutateAll: async (query, action) => {
    const targets: MutationInput['targets'] = []
    let cursor: Record<string, number> | undefined
    do {
      const page = await demoAPI.query(query, cursor)
      targets.push(...page.items.map((c) => ({ accountId: c.accountId, threadId: c.id })))
      cursor = page.next
    } while (cursor)
    return demoAPI.mutate({ targets, action })
  },
  undo: async (id) => {
    const entries = undoStack.get(id) || []
    for (const [key, value] of entries) {
      if (value === undefined) changes.delete(key)
      else changes.set(key, value)
    }
    changed()
    return { changed: entries.length, failures: [] }
  },
  folder: async (input) => {
    await demoAPI.mailboxes(input.accountId)
    const boxes = folders.get(input.accountId)!
    if (input.operation === 'create')
      boxes.push({
        id: crypto.randomUUID(),
        name: input.name!,
        accountId: input.accountId,
        parentId: input.parentId || null,
        role: null,
        unreadEmails: 0,
        totalEmails: 0,
        rights,
      })
    if (input.operation === 'rename') {
      const b = boxes.find((b) => b.id === input.id)
      if (b) b.name = input.name!
    }
    if (input.operation === 'delete') {
      if (boxes.some((b) => b.parentId === input.id))
        throw new Error('Delete or move the folders inside it first.')
      folders.set(
        input.accountId,
        boxes.filter((b) => b.id !== input.id),
      )
    }
    changed()
  },
  resumeDraft: async (accountId, messageId) => {
    const linked = [...drafts.values()].find(
      (d) => d.accountId === accountId && d.serverId === messageId,
    )
    if (!linked) throw new Error('No server draft is available.')
    return linked
  },
  stageRemoteAttachments: async () => [],
  drafts: async () => [...drafts.values()],
  saveDraft: async (draft) => {
    drafts.set(draft.id, draft)
    return draft
  },
  syncDraft: async (draft) => {
    const result = fileDraft({ ...draft, status: 'synced' as const })
    drafts.set(draft.id, result)
    if (result.serverId) changed()
    return result
  },
  deleteDraft: async (id) => {
    unfileDraft(drafts.get(id))
    drafts.delete(id)
    changed()
  },
  deleteServerDraft: async (accountId, messageId) => {
    if (serverDrafts.delete(messageId)) {
      for (const draft of drafts.values())
        if (draft.accountId === accountId && draft.serverId === messageId) drafts.delete(draft.id)
      return changed()
    }
    const accountIndex = demoAccounts.findIndex((a) => a.id === accountId)
    changes.set(accountIndex + ':' + messageId.replace('message-', ''), null)
    changed()
  },
  send: async (draft) => {
    await pause(500)
    // Recipient addresses choose an outcome, so every result can be reviewed without a server.
    const recipients = [...draft.to, ...draft.cc, ...draft.bcc]
    const has = (word: string) => recipients.some((a) => a.email.toLowerCase().includes(word))
    if (has('nologin')) {
      drafts.set(draft.id, {
        ...draft,
        status: 'error',
        error: 'The outgoing server rejected the username or password.',
        errorKind: 'outgoingAuthentication',
      })
      throw new Error('The outgoing server rejected the username or password. Nothing was sent.')
    }
    if (has('unconfirmed')) {
      drafts.set(draft.id, { ...draft, status: 'uncertain' })
      submissionDrafts.set(draft.id, draft)
      submissions = [
        {
          draftId: draft.id,
          accountId: draft.accountId,
          subject: draft.subject,
          at: new Date().toISOString(),
          state: 'uncertain',
        },
        ...submissions,
      ]
      emitSubmissions()
      return {
        status: 'uncertain',
        message: 'Delivery is not confirmed. Your draft is safe. Check status before trying again.',
      }
    }
    unfileDraft(drafts.get(draft.id) || draft)
    drafts.delete(draft.id)
    // Record the outcome before announcing the change, as the desktop app does.
    queueMicrotask(changed)
    if (has('refused')) {
      const rejected = recipients.filter((a) => a.email.toLowerCase().includes('refused'))
      submissionDrafts.set(draft.id, draft)
      submissions = [
        {
          draftId: draft.id,
          accountId: draft.accountId,
          subject: draft.subject,
          at: new Date().toISOString(),
          state: 'partial',
          rejected,
        },
        ...submissions,
      ]
      emitSubmissions()
      return { status: 'partial', message: 'Sent to some recipients.', rejected, sentCopy: 'filed' }
    }
    if (has('nocopy')) {
      submissions = [
        {
          draftId: draft.id,
          accountId: draft.accountId,
          subject: draft.subject,
          at: new Date().toISOString(),
          state: 'sent',
          sentCopy: 'pending',
        },
        ...submissions,
      ]
      emitSubmissions()
      return { status: 'sent', message: 'Message sent. Sent copy pending.', sentCopy: 'pending' }
    }
    return { status: 'sent', message: 'Demo · no email was sent.', sentCopy: 'filed' }
  },
  holdSend: async (draft) => {
    await pause(120)
    const seconds = settings.undoSendSeconds ?? 5
    const send: HeldSend = {
      draftId: draft.id,
      accountId: draft.accountId,
      subject: draft.subject,
      sendAt: new Date(Date.now() + seconds * 1000).toISOString(),
    }
    held.set(draft.id, {
      send,
      status: draft.status,
      timer: setTimeout(() => void releaseHeld(draft.id), seconds * 1000),
    })
    drafts.set(draft.id, { ...draft, status: 'sending' })
    emitHeld()
    changed()
    return send
  },
  heldSends: async () => [...held.values()].map((h) => h.send),
  cancelSend: async (draftId) => {
    const entry = held.get(draftId)
    if (!entry) throw new Error('This message has already been sent, so it can’t be undone.')
    clearTimeout(entry.timer)
    held.delete(draftId)
    const draft = { ...drafts.get(draftId)!, status: entry.status }
    drafts.set(draftId, draft)
    emitHeld()
    changed()
    return draft
  },
  sendNow: (draftId) => releaseHeld(draftId),
  reconcile: async (draftId) => {
    await pause(600)
    const submission = submissions.find((s) => s.draftId === draftId)
    if (submission?.state === 'uncertain')
      return {
        status: 'uncertain',
        message:
          'Delivery is still unconfirmed. Check Sent or the server before creating a replacement message.',
      }
    return { status: 'sent', message: 'This message has already been sent.' }
  },
  submissions: async () => [...submissions],
  retrySentCopy: async (draftId) => {
    await pause(500)
    submissionFor(draftId)
    submissions = submissions.filter((s) => s.draftId !== draftId)
    emitSubmissions()
    return { status: 'sent', message: 'Copy saved to Sent.', sentCopy: 'filed' }
  },
  recoverRejected: async (draftId) => {
    const submission = submissionFor(draftId)
    const source = submissionDrafts.get(draftId)
    if (submission.state !== 'partial' || !source)
      throw new Error('There are no refused recipients to recover for this message.')
    const refused = new Set(submission.rejected?.map((a) => a.email.toLowerCase()))
    const only = (list: Draft['to']) => list.filter((a) => refused.has(a.email.toLowerCase()))
    const recovery = copyOf(source, {
      to: only(source.to),
      cc: only(source.cc),
      bcc: only(source.bcc),
    })
    drafts.set(recovery.id, recovery)
    submissions = submissions.filter((s) => s.draftId !== draftId)
    emitSubmissions()
    changed()
    return recovery
  },
  replaceUncertain: async (draftId) => {
    const submission = submissionFor(draftId)
    const source = submissionDrafts.get(draftId)
    if (submission.state !== 'uncertain' || !source)
      throw new Error('Only an unconfirmed message can be replaced.')
    const replacement = copyOf(source, {})
    drafts.set(replacement.id, replacement)
    changed()
    return replacement
  },
  dismissSubmission: async (draftId) => {
    submissions = submissions.filter((s) => s.draftId !== draftId)
    const draft = drafts.get(draftId)
    if (draft?.status === 'uncertain') drafts.delete(draftId)
    emitSubmissions()
    changed()
  },
  stageAttachments: async () => {
    throw new Error('Native file attachments are available in the desktop app.')
  },
  attachment: async () => {
    throw new Error('Attachment downloads require the desktop app.')
  },
  inlineImage: async () => '',
  remoteImage: async (url) => demoImage(url) ?? '',
  senderAvatar: async (email) => {
    if (!settings.remoteImages) return null
    // Medium's fetched icon can render as an empty dark tile; show the sender initial instead.
    if (email.trim().toLowerCase() === 'digest@medium.com') return null
    try {
      if (window.mail) return window.mail.senderAvatar(email)
      const response = await fetch(`/__demo/avatar?email=${encodeURIComponent(email)}`, {
        credentials: 'omit',
      })
      if (!response.ok) return null
      const result: { image: string | null } = await response.json()
      return result.image
    } catch {
      return null
    }
  },
  unsubscribe: async () => {
    await pause(1200)
    return { kind: 'done' }
  },
  openExternal: async (url) => {
    if (/^https?:/.test(url)) window.open(url, '_blank', 'noopener,noreferrer')
  },
  settings: async (value) => {
    settings = value
    return value
  },
  restart: async () => location.reload(),
  diagnostics: async () =>
    JSON.stringify({ mode: 'demo', message: 'Mail data is generated locally.' }, null, 2),
  ready: async () => {},
  onEvent: (listener) => {
    listeners.add(listener)
    return () => {
      listeners.delete(listener)
    }
  },
}
