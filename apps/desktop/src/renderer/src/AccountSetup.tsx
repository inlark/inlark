import { cn } from '@inlark/ui'
import {
  Fragment,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type FormEvent,
  type InputHTMLAttributes,
  type ReactNode,
} from 'react'
import { useQuery } from '@tanstack/react-query'
import { z } from 'zod'
import {
  AlertCircle,
  ArrowLeft,
  Check,
  LockKeyhole,
  PenLine,
  ShieldCheck,
  ShieldX,
  X as Cross,
} from '@inlark/ui/icons'
import { Button, Checkbox, Spinner } from '@inlark/ui'
import {
  accountSchema,
  friendlyError,
  isGmailAddress,
  isGoogleMailHost,
  isMicrosoftMailHost,
  isMicrosoftPersonalHost,
  passwordFor,
  type Account,
  type Bootstrap,
  type CertificateDetails,
  type CertificateProblem,
  type ConnectInput,
  type ConnectionCheck,
  type ConnectionConfig,
  type ConnectionSettings,
  type ConnectionTest,
  type DiscoveryCandidate,
  type DiscoveryResult,
  type DiscoverySource,
  type FolderMappingReview,
  type FolderMappings,
  type Protocol,
  type ServerSettings,
  type TransportSecurity,
  type TrustedCertificate,
} from '@inlark/core'
import { api, isDemo } from './api'
import { queryClient } from './cache'
import { SegmentedControl } from './SegmentedControl'
import { chordKeys } from './shortcuts'
import { FolderMappingEditor, folderReviewForSetup, initialFolderChoices } from './FolderMappings'
import { GoogleAppPasswordGuide } from './GoogleAppPasswordGuide'
import {
  MicrosoftSignInCard,
  type MicrosoftProblem,
  type MicrosoftSignInState,
} from './MicrosoftSignInCard'

/** `signIn` repeats a saved connection's login; `edit` opens its server settings for changes. */
export type SetupMode = 'add' | 'signIn' | 'edit'
/** The step of setup on screen: the address, its server and login, or folders that need a choice. */
export type SetupPhase = 'email' | 'server' | 'folders'
type ServerKind = 'incoming' | 'outgoing'
type ServerFields = {
  host: string
  port: string
  security: TransportSecurity
  certificate?: TrustedCertificate
}
interface Fields {
  protocol: Protocol
  serverUrl: string
  incoming: ServerFields
  outgoing: ServerFields
  username: string
  outgoingUsername: string
  sameLogin: boolean
}
/** Where the settings on screen came from, so the user can judge them before signing in. */
type Origin = { kind: 'candidate'; index: number } | { kind: 'saved' } | { kind: 'manual' }

const defaultPorts = {
  incoming: { tls: 993, starttls: 143 },
  outgoing: { tls: 465, starttls: 587 },
} as const
const securityOptions = [
  { value: 'tls', label: 'SSL/TLS' },
  { value: 'starttls', label: 'STARTTLS' },
] as const
const protocolOptions = [
  { value: 'imap', label: 'IMAP and SMTP' },
  { value: 'jmap', label: 'JMAP' },
] as const
const securityLabel = { tls: 'SSL/TLS', starttls: 'STARTTLS' } as const
const sourceLabels: Record<DiscoverySource, string> = {
  'jmap-srv': 'Found in the domain’s DNS records',
  'jmap-well-known': 'Found at the domain’s JMAP address',
  autoconfig: 'From the domain’s published configuration',
  'imap-srv': 'Found in the domain’s DNS records',
  directory: 'From a public directory of mail providers',
  mx: 'Found from the domain’s mail servers',
  cname: 'Found in the domain’s DNS records',
}
const sourceLabel = (candidate: DiscoveryCandidate) =>
  candidate.protocol !== 'imap' || !candidate.provider || candidate.source === 'directory'
    ? sourceLabels[candidate.source]
    : candidate.source === 'mx' || candidate.source === 'cname'
      ? candidate.provider + ' handles this domain’s mail'
      : 'From ' + candidate.provider + '’s published configuration'
/** Gmail and Google Workspace sign in to IMAP and SMTP only with an app password. */
const usesGoogle = (fields: Fields) =>
  fields.protocol === 'imap' && isGoogleMailHost(fields.incoming.host)
/** Outlook.com and Microsoft 365 take no password at all, only Microsoft's own sign-in. */
const usesMicrosoft = (fields: Fields) =>
  fields.protocol === 'imap' && isMicrosoftMailHost(fields.incoming.host)
const sameAddress = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase()

const blankServer = (kind: ServerKind): ServerFields => ({
  host: '',
  port: String(defaultPorts[kind].tls),
  security: 'tls',
})
const blankFields = (email: string): Fields => ({
  protocol: 'imap',
  serverUrl: '',
  incoming: blankServer('incoming'),
  outgoing: blankServer('outgoing'),
  username: email,
  outgoingUsername: email,
  sameLogin: true,
})
function fieldsFrom(source: ConnectionConfig | DiscoveryCandidate, email: string): Fields {
  if (source.protocol === 'jmap')
    return {
      ...blankFields(email),
      protocol: 'jmap',
      serverUrl: source.serverUrl,
      username: source.username || email,
      outgoingUsername: source.username || email,
    }
  const server = (s: ServerSettings): ServerFields => ({
    host: s.host,
    port: String(s.port),
    security: s.security,
    ...(s.certificate ? { certificate: s.certificate } : {}),
  })
  const username = source.incoming.username || email
  const outgoingUsername = source.outgoing.username || username
  return {
    protocol: 'imap',
    serverUrl: '',
    incoming: server(source.incoming),
    outgoing: server(source.outgoing),
    username,
    outgoingUsername,
    sameLogin:
      'outgoingSameCredentials' in source
        ? source.outgoingSameCredentials
        : outgoingUsername === username,
  }
}
const hostOf = (url: string) => {
  try {
    return new URL(url).host
  } catch {
    return url
  }
}
const candidateTitle = (c: DiscoveryCandidate) =>
  c.protocol === 'jmap' ? hostOf(c.serverUrl) : c.provider || c.incoming.host
const emailSchema = z.email()

function TextField({
  label,
  error,
  hint,
  className,
  ...props
}: InputHTMLAttributes<HTMLInputElement> & {
  label: string
  error?: string
  hint?: ReactNode
}) {
  const id = useId()
  return (
    <label
      className={cn(
        "form-field mt-3.75 [&_input]:mt-1.5 [&_input]:text-[12px] [&_input[aria-invalid='true']]:border-danger/70",
        className,
      )}
    >
      {label}
      <input
        aria-invalid={error ? true : undefined}
        aria-describedby={error || hint ? id : undefined}
        {...props}
      />
      {error ? (
        <span id={id} className="field-error block mt-1.25 text-[11px] text-danger">
          {error}
        </span>
      ) : (
        hint && (
          <span id={id} className="field-hint text-muted text-[11px] block mt-1.25">
            {hint}
          </span>
        )
      )}
    </label>
  )
}

function CheckRow({
  label,
  host,
  check,
  pending,
}: {
  label: string
  host: string
  check?: ConnectionCheck
  pending: boolean
}) {
  return (
    <li
      className={cn(
        'connection-check grid grid-cols-[16px_64px_minmax(0,_auto)_minmax(0,_1fr)] gap-2.5 items-baseline py-2.5 px-3.5',
        'text-[12px] [&+.connection-check]:border-t [&+.connection-check]:border-solid',
        '[&+.connection-check]:border-t-border [&_strong]:font-medium [&.ok_.connection-check-icon]:text-success',
        '[&.ok_.connection-check-result]:text-success [&.failed_.connection-check-icon]:text-danger',
        '[&.failed_.connection-check-result]:text-danger',
        check ? (check.ok ? 'ok' : 'failed') : 'pending',
      )}
    >
      <span className="connection-check-icon flex self-center text-muted">
        {check ? (
          check.ok ? (
            <Check size={13} />
          ) : (
            <Cross size={13} />
          )
        ) : pending ? (
          <Spinner size={12} />
        ) : null}
      </span>
      <strong>{label}</strong>
      <span className="connection-check-host text-muted overflow-hidden text-ellipsis whitespace-nowrap">
        {host}
      </span>
      <span className="connection-check-result text-muted leading-[1.5]">
        {check
          ? check.ok
            ? check.note || 'Signed in'
            : check.certificate
              ? 'Stopped before signing in: ' +
                problemTitles[check.certificate.problem].toLowerCase()
              : // The steps under Sign in say the rest.
                check.fix === 'outlookImap' || check.fix === 'microsoftImapAdmin'
                ? 'IMAP is switched off for this mailbox'
                : check.error || 'Sign-in failed'
          : pending
            ? 'Checking…'
            : 'Not checked'}
      </span>
    </li>
  )
}

const problemTitles: Record<CertificateProblem, string> = {
  selfSigned: 'Self-signed certificate',
  unknownIssuer: 'Certificate from an unknown authority',
  otherName: 'Certificate for another server name',
  changed: 'Certificate changed',
  expired: 'Certificate expired',
  notYetValid: 'Certificate not valid yet',
}
const certificateDate = new Intl.DateTimeFormat(undefined, {
  year: 'numeric',
  month: 'short',
  day: 'numeric',
})
const isLocal = (host: string) => /^(localhost|127(\.\d{1,3}){3}|\[?::1\]?)$/i.test(host)
/** Long enough to recognize, short enough for one line. */
const shortFingerprint = (sha256: string) => sha256.slice(0, 11) + '…' + sha256.slice(-11)

function certificateExplanation(certificate: CertificateDetails, host: string) {
  const local = isLocal(host)
  const intercepted = 'but it could also mean someone is intercepting the connection.'
  switch (certificate.problem) {
    case 'selfSigned':
      return (
        'No certificate authority vouches for it. ' +
        (local
          ? 'That’s normal for a bridge on this computer, such as Proton Mail Bridge.'
          : 'That’s common for self-hosted servers, ' + intercepted)
      )
    case 'unknownIssuer':
      return (
        'It’s issued by ' +
        certificate.issuer +
        ', an authority this computer doesn’t trust. ' +
        (local
          ? 'That’s normal for a server on this computer.'
          : 'That’s common on private networks, ' + intercepted)
      )
    case 'otherName':
      return (
        'It’s issued for ' +
        (certificate.names.join(', ') || certificate.subject) +
        ', not ' +
        host +
        '. If one of those names is your server, use it instead.'
      )
    case 'changed':
      return (
        'It isn’t the certificate you trusted before. ' +
        (local
          ? 'That’s expected after the bridge is reinstalled or reset.'
          : 'That’s expected after the certificate is renewed, ' + intercepted)
      )
    case 'expired':
      return (
        'It expired on ' +
        certificateDate.format(new Date(certificate.validTo)) +
        ', so it can’t be trusted. Renew it on the server, then try again.'
      )
    case 'notYetValid':
      return (
        'It isn’t valid until ' +
        certificateDate.format(new Date(certificate.validFrom)) +
        '. Check that this computer’s date and time are correct.'
      )
  }
}

/** A certificate that stopped the connection check, with what the user needs to judge it. */
function CertificateReview({
  certificate,
  host,
  servers,
  action,
  disabled,
  onTrust,
}: {
  certificate: CertificateDetails
  host: string
  servers: ServerKind[]
  action: string
  disabled: boolean
  onTrust: () => void
}) {
  const trustable = certificate.problem !== 'expired' && certificate.problem !== 'notYetValid'
  const names = certificate.names.filter((name) => name !== certificate.subject)
  return (
    <div className="certificate-review mt-3 pt-3 pb-3.5 px-3.5 border border-solid border-border-strong rounded-lg bg-field text-[12px]">
      <div className="flex items-start gap-2.5">
        <ShieldX size={15} className="shrink-0 mt-[1px] text-danger" />
        <div className="min-w-0">
          <div className="flex flex-wrap items-baseline gap-[2px_10px]">
            <strong className="font-medium text-strong">
              {problemTitles[certificate.problem]}
            </strong>
            <span className="text-[11px] text-muted">
              {host} ·{' '}
              {servers.length > 1
                ? 'incoming and outgoing'
                : servers[0] === 'incoming'
                  ? 'incoming'
                  : 'outgoing'}
            </span>
          </div>
          <p className="mt-1 mb-0 mx-0 text-secondary leading-[1.6]">
            {certificateExplanation(certificate, host)}
          </p>
        </div>
      </div>
      <dl
        className={cn(
          'certificate-details [&>div]:grid [&>div]:grid-cols-[92px_minmax(0,_1fr)] [&>div]:gap-3 [&>div]:py-1.5',
          '[&_dt]:text-muted [&_dd]:m-0 [&_dd]:min-w-0 [&_dd]:text-foreground [&_dd]:[overflow-wrap:anywhere]',
          'mt-2.5 mb-0 ml-6.25 mr-0 text-[11px]',
        )}
      >
        <div>
          <dt>Issued to</dt>
          <dd>
            {certificate.subject}
            {names.length > 0 && <span className="text-muted"> · {names.join(', ')}</span>}
          </dd>
        </div>
        <div>
          <dt>Issued by</dt>
          <dd>{certificate.issuer}</dd>
        </div>
        <div>
          <dt>Valid</dt>
          <dd className="tabular-nums">
            {certificateDate.format(new Date(certificate.validFrom))} –{' '}
            {certificateDate.format(new Date(certificate.validTo))}
          </dd>
        </div>
        <div>
          <dt>SHA-256</dt>
          <dd className="font-mono text-[10.5px] leading-[1.7] select-all">
            {/* Breaks after 16 of the 32 pairs when it doesn't fit on one line. */}
            {certificate.sha256.slice(0, 48)}
            <wbr />
            {certificate.sha256.slice(48)}
          </dd>
        </div>
      </dl>
      {trustable && (
        <div className="flex items-center gap-3 mt-3 ml-6.25 max-[700px]:flex-col max-[700px]:items-start">
          <p className="flex-1 m-0 text-[11px] text-muted leading-[1.6]">
            Trust it only if you expect it, for example by comparing the fingerprint with the one
            your server or bridge shows. inlark will accept exactly this certificate and stop if it
            ever changes.
          </p>
          <Button size="small" className="shrink-0" disabled={disabled} onClick={onTrust}>
            <ShieldCheck size={13} />
            {action}
          </Button>
        </div>
      )}
    </div>
  )
}

/** Each certificate that stopped a server, once, with the servers that presented it. */
function certificateReviews(test?: ConnectionTest) {
  const reviews: { certificate: CertificateDetails; servers: ServerKind[] }[] = []
  for (const kind of ['incoming', 'outgoing'] as const) {
    const certificate = test?.[kind]?.certificate
    if (!certificate) continue
    const same = reviews.find((r) => r.certificate.sha256 === certificate.sha256)
    if (same) same.servers.push(kind)
    else reviews.push({ certificate, servers: [kind] })
  }
  return reviews
}

/** The server settings of a discovered or saved configuration, shown before any password is sent. */
function ServerSummary({ fields }: { fields: Fields }) {
  return fields.protocol === 'jmap' ? (
    <dl
      className={cn(
        'server-summary [&>div]:grid [&>div]:grid-cols-[118px_minmax(0,_1fr)] [&>div]:gap-3 [&>div]:py-2 [&>div]:px-0',
        '[&>div+div]:border-t [&>div+div]:border-solid [&>div+div]:border-t-border [&_dt]:text-muted [&_dd]:flex',
        '[&_dd]:flex-wrap [&_dd]:gap-[4px_14px] [&_dd]:m-0 [&_dd]:min-w-0 [&_dd]:text-foreground',
        '[&_dd]:[overflow-wrap:anywhere] m-0 text-[12px]',
      )}
    >
      <div>
        <dt>Server · JMAP</dt>
        <dd>
          <span className="server-host font-medium text-strong">{fields.serverUrl}</span>
        </dd>
      </div>
    </dl>
  ) : (
    <dl
      className={cn(
        'server-summary [&>div]:grid [&>div]:grid-cols-[118px_minmax(0,_1fr)] [&>div]:gap-3 [&>div]:py-2 [&>div]:px-0',
        '[&>div+div]:border-t [&>div+div]:border-solid [&>div+div]:border-t-border [&_dt]:text-muted [&_dd]:flex',
        '[&_dd]:flex-wrap [&_dd]:gap-[4px_14px] [&_dd]:m-0 [&_dd]:min-w-0 [&_dd]:text-foreground',
        '[&_dd]:[overflow-wrap:anywhere] m-0 text-[12px]',
      )}
    >
      {(['incoming', 'outgoing'] as const).map((kind) => (
        <div key={kind}>
          <dt>{kind === 'incoming' ? 'Incoming · IMAP' : 'Outgoing · SMTP'}</dt>
          <dd>
            <span className="server-host font-medium text-strong">{fields[kind].host}</span>
            <span className="server-meta text-secondary tabular-nums">
              Port {fields[kind].port} · {securityLabel[fields[kind].security]}
            </span>
            {fields[kind].certificate && (
              <span
                className="server-certificate inline-flex items-center gap-1.25 text-secondary"
                title={'SHA-256 ' + fields[kind].certificate.sha256}
              >
                <ShieldCheck size={12} className="text-success" />
                Trusted certificate
              </span>
            )}
          </dd>
        </div>
      ))}
    </dl>
  )
}

/**
 * Says where a typed password goes, beside the field that takes it: the moment someone decides
 * whether to trust a new mail app with it.
 */
function PasswordDestination({ fields, app }: { fields: Fields; app: boolean }) {
  const jmap = fields.protocol === 'jmap'
  const hosts = [
    ...new Set(
      jmap
        ? [hostOf(fields.serverUrl.trim())]
        : [fields.incoming.host.trim(), fields.outgoing.host.trim()],
    ),
  ].filter(Boolean)
  // JMAP is allowed over plain HTTP only to a server on this computer.
  const encrypted = !jmap || /^https:/i.test(fields.serverUrl.trim())
  return (
    <p className="password-destination flex gap-2 mt-3 mb-0 mx-0 text-[11px] leading-[1.6] text-muted [&_svg]:shrink-0 [&_svg]:mt-[3px]">
      <LockKeyhole size={13} />
      <span>
        {!jmap && !fields.sameLogin ? (
          'Each password is sent only to its own server'
        ) : (
          <>
            {'Your ' + (app ? 'app password' : 'password') + ' is sent only to '}
            {hosts.length
              ? hosts.map((host, index) => (
                  <Fragment key={host}>
                    {index > 0 && ' and '}
                    <span className="text-secondary [overflow-wrap:anywhere]">{host}</span>
                  </Fragment>
                ))
              : jmap
                ? 'the server above'
                : 'the servers above'}
          </>
        )}
        {encrypted ? ', over an encrypted connection.' : '.'} It never passes through inlark.
      </span>
    </p>
  )
}

export function AccountSetup({
  bootstrap,
  existing,
  mode = existing ? 'signIn' : 'add',
  welcome = false,
  onDone,
  onBack,
  onPhaseChange,
}: {
  bootstrap: Bootstrap
  existing?: Account
  mode?: SetupMode
  /**
   * The first account, set up on the welcome screen: there is nothing to go back to, and the
   * screen introduces the first step itself.
   */
  welcome?: boolean
  onDone: (message: string) => void
  onBack?: () => void
  onPhaseChange?: (phase: SetupPhase) => void
}) {
  const [phase, setPhase] = useState<SetupPhase>(existing ? 'server' : 'email')
  const [email, setEmail] = useState(existing?.email || '')
  const [emailError, setEmailError] = useState('')
  const [discovering, setDiscovering] = useState(false)
  const [discovery, setDiscovery] = useState<DiscoveryResult>()
  const [notice, setNotice] = useState('')
  const [origin, setOrigin] = useState<Origin>({ kind: 'manual' })
  const [editing, setEditing] = useState(mode === 'edit')
  const [fields, setFields] = useState<Fields>(() => blankFields(existing?.email || ''))
  const [password, setPassword] = useState('')
  const [outgoingPassword, setOutgoingPassword] = useState('')
  const [remember, setRemember] = useState(bootstrap.secureStorage)
  const [name, setName] = useState(existing?.name || '')
  const [senderName, setSenderName] = useState(existing?.senderName || '')
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [error, setError] = useState('')
  const [busy, setBusy] = useState<'signingIn' | 'testing' | 'connecting'>()
  const [signIn, setSignIn] = useState<MicrosoftSignInState>({ phase: 'idle' })
  const [signInProblem, setSignInProblem] = useState<MicrosoftProblem>()
  /** The sign-in waiting in the browser, abandoned if this form goes away first. */
  const waiting = useRef<string>(undefined)
  /** Counts browser sign-ins, so one that was abandoned changes nothing when it comes back. */
  const signInRun = useRef(0)
  const gone = useRef(false)
  useEffect(() => {
    gone.current = false
    return () => {
      gone.current = true
      signInRun.current++
      if (waiting.current) void api.cancelMicrosoftSignIn(waiting.current).catch(() => undefined)
    }
  }, [])
  const [test, setTest] = useState<ConnectionTest>()
  const [review, setReview] = useState<FolderMappingReview>()
  const [choices, setChoices] = useState<FolderMappings>({})
  /** Only the check for the settings still on screen may proceed to saving the account. */
  const checkRun = useRef(0)
  const pending = useRef<ConnectInput>(undefined)
  const lookup = useRef(0)
  const form = useRef<HTMLFormElement>(null)
  const saved = useQuery({
    queryKey: ['connection-settings', existing?.connectionId],
    queryFn: () => api.connectionSettings(existing!.connectionId),
    enabled: !!existing,
    staleTime: 0,
    gcTime: 0,
    retry: false,
  })
  const savedSettings: ConnectionSettings | undefined = saved.data
  useEffect(() => {
    if (!existing) return
    if (savedSettings) {
      const address =
        savedSettings.config.protocol === 'imap' ? savedSettings.config.email : existing.email
      setEmail(address)
      setFields(fieldsFrom(savedSettings.config, address))
      setOrigin({ kind: 'saved' })
      setRemember(savedSettings.remember)
      setName(savedSettings.name || existing.name)
    } else if (saved.isError) {
      // Without saved settings, the user can still enter them again.
      setFields({ ...blankFields(existing.email), protocol: existing.protocol || 'jmap' })
      setEditing(true)
      setNotice('The saved server settings couldn’t be loaded. Enter them again below.')
    }
  }, [savedSettings, saved.isError])
  const loadingSaved = !!existing && saved.isPending
  // Before paint, so whatever frames the form never shows the previous step's surroundings.
  useLayoutEffect(() => onPhaseChange?.(phase), [phase])
  useEffect(() => {
    // The folder step replaces the focused button, so move focus to its first choice.
    if (phase === 'folders')
      requestAnimationFrame(() => document.getElementById('folder-role-sent')?.focus())
  }, [phase])
  const domain = email.split('@')[1] || 'example.com'
  const candidates = discovery?.candidates || []
  const selected = origin.kind === 'candidate' ? candidates[origin.index] : undefined

  /** Any change invalidates an earlier connection check and the message it produced. */
  const changed = (...keys: string[]) => {
    checkRun.current++
    if (busy === 'testing') setBusy(undefined)
    pending.current = undefined
    setTest(undefined)
    setError('')
    if (keys.some((key) => errors[key]))
      setErrors((current) => {
        const next = { ...current }
        for (const key of keys) delete next[key]
        return next
      })
  }
  const update = (patch: Partial<Fields>, ...keys: string[]) => {
    setFields((current) => ({ ...current, ...patch }))
    changed(...keys)
  }
  const updateServer = (kind: ServerKind, patch: Partial<ServerFields>, ...keys: string[]) => {
    setFields((current) => ({ ...current, [kind]: { ...current[kind], ...patch } }))
    changed(...keys.map((key) => 'config.' + kind + '.' + key))
  }
  const setSecurity = (kind: ServerKind, security: TransportSecurity) =>
    setFields((current) => {
      const server = current[kind]
      // Follow the standard port unless the user entered their own.
      const standard =
        !server.port.trim() || Number(server.port) === defaultPorts[kind][server.security]
      return {
        ...current,
        [kind]: {
          ...server,
          security,
          port: standard ? String(defaultPorts[kind][security]) : server.port,
        },
      }
    })
  const choose = (index: number, result = discovery) => {
    const candidate = result?.candidates[index]
    if (!candidate) return
    setOrigin({ kind: 'candidate', index })
    setFields((current) => {
      const next = fieldsFrom(candidate, email.trim())
      // Keep a typed login, but don't carry a previous provider's suggested login across.
      const suggested = selected ? fieldsFrom(selected, email.trim()).username : email.trim()
      return current.username && current.username !== suggested
        ? { ...next, username: current.username }
        : next
    })
    setEditing(false)
    setErrors({})
    changed()
  }
  const manual = () => {
    setEditing(true)
    setOrigin({ kind: 'manual' })
    setErrors({})
    changed()
  }
  const findSettings = async () => {
    const address = email.trim().toLowerCase()
    if (!emailSchema.safeParse(address).success) {
      setEmailError('Enter a valid email address.')
      return
    }
    // A sign-in belongs to the address it was made for.
    setSignIn({ phase: 'idle' })
    setSignInProblem(undefined)
    const token = ++lookup.current
    setDiscovering(true)
    setEmailError('')
    setNotice('')
    setError('')
    try {
      const result = await api.discover(address)
      if (token !== lookup.current) return
      setDiscovery(result)
      setEmail(result.email)
      if (result.candidates.length) {
        setFields(fieldsFrom(result.candidates[0], result.email))
        setOrigin({ kind: 'candidate', index: 0 })
        setEditing(false)
      } else {
        setFields(blankFields(result.email))
        setOrigin({ kind: 'manual' })
        setEditing(true)
        setNotice(
          'No settings are published for ' + result.domain + '. Enter your server details below.',
        )
      }
    } catch (e) {
      if (token !== lookup.current) return
      setDiscovery(undefined)
      setFields(blankFields(address))
      setOrigin({ kind: 'manual' })
      setEditing(true)
      setNotice(
        'Settings for ' +
          (address.split('@')[1] || 'this address') +
          ' couldn’t be looked up. ' +
          friendlyError(e) +
          ' Enter your server details below.',
      )
    } finally {
      if (token === lookup.current) setDiscovering(false)
    }
    setTest(undefined)
    setErrors({})
    setPhase('server')
  }
  const setUpManually = () => {
    const address = email.trim().toLowerCase()
    lookup.current++
    setDiscovering(false)
    setDiscovery(undefined)
    setNotice('')
    setFields((current) => ({
      ...current,
      username: current.username || address,
      outgoingUsername: current.outgoingUsername || address,
    }))
    manual()
    setPhase('server')
  }
  const editAddress = (address: string) => {
    // A slow lookup for the previous address must never replace what the user just typed.
    lookup.current++
    setDiscovering(false)
    if (!sameAddress(email, address)) {
      setFields(blankFields(''))
      setPassword('')
      setOutgoingPassword('')
    }
    setEmail(address)
    setEmailError('')
  }
  const details = { name: name.trim(), senderName: senderName.trim() || undefined, remember }

  /**
   * Builds and validates the request, marking any field the schema rejects. With `signedIn`, a
   * Microsoft sign-in takes the place of the password, for `address` when that differs from the
   * one in the form.
   */
  const validate = (
    current: Fields,
    signedIn?: Extract<MicrosoftSignInState, { phase: 'signedIn' }>,
    address = email.trim(),
  ): ConnectInput | undefined => {
    // Microsoft signs in one account, which is also the login name on both of its servers.
    if (signedIn) current = { ...current, username: address, sameLogin: true }
    const config =
      current.protocol === 'jmap'
        ? {
            protocol: 'jmap' as const,
            serverUrl: current.serverUrl.trim(),
            username: current.username.trim(),
          }
        : {
            protocol: 'imap' as const,
            email: address,
            incoming: {
              host: current.incoming.host,
              port: Number(current.incoming.port.trim()) || 0,
              security: current.incoming.security,
              username: current.username.trim(),
              ...(current.incoming.certificate
                ? { certificate: current.incoming.certificate }
                : {}),
            },
            outgoing: {
              host: current.outgoing.host,
              port: Number(current.outgoing.port.trim()) || 0,
              security: current.outgoing.security,
              username: (current.sameLogin ? current.username : current.outgoingUsername).trim(),
              ...(current.outgoing.certificate
                ? { certificate: current.outgoing.certificate }
                : {}),
            },
            outgoingSameCredentials: current.sameLogin,
          }
    const imap = current.protocol === 'imap'
    const separate = imap && !current.sameLogin
    // Google shows an app password in groups of four; the spaces aren't part of it. Each password
    // follows its own server, so a separate login for another provider is sent as typed.
    const parsed = accountSchema.safeParse({
      config,
      ...(signedIn
        ? { microsoft: signedIn.grant ? { grant: signedIn.grant } : {} }
        : {
            password: imap ? passwordFor(current.incoming.host, password) : password,
            ...(separate && outgoingPassword
              ? { outgoingPassword: passwordFor(current.outgoing.host, outgoingPassword) }
              : {}),
          }),
      ...details,
      ...(existing ? { connectionId: existing.connectionId } : {}),
      ...(savedSettings?.folders ? { folders: savedSettings.folders } : {}),
    })
    if (parsed.success) {
      setErrors({})
      return parsed.data
    }
    const found: Record<string, string> = {}
    for (const issue of parsed.error.issues) {
      const key = issue.path.join('.')
      found[key] ??= issue.message
    }
    setErrors(found)
    // Server fields can only show their errors while they are editable.
    if (Object.keys(found).some((key) => key.startsWith('config.'))) setEditing(true)
    requestAnimationFrame(() =>
      form.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus(),
    )
    return undefined
  }
  const connect = async (input: ConnectInput) => {
    setBusy('connecting')
    setError('')
    try {
      // The label, sender name and storage choice can change during the server check.
      await api.connect({ ...input, ...latest.current.details })
      await queryClient.invalidateQueries({ queryKey: ['bootstrap'] })
      onDone(
        mode === 'add'
          ? 'Account connected.'
          : mode === 'edit'
            ? 'Connection updated.'
            : 'Signed in.',
      )
    } catch (e) {
      setError(friendlyError(e))
      setBusy(undefined)
    }
  }
  const submit = async (event: FormEvent) => {
    event.preventDefault()
    if (busy || discovering) return
    if (phase === 'email') return void findSettings()
    if (phase === 'folders') {
      if (pending.current) await connect({ ...pending.current, folders: choices })
      return
    }
    // Manual JMAP setup can use a login alone. IMAP also needs the address from the first step.
    if (fields.protocol === 'imap' && !emailSchema.safeParse(email.trim()).success) {
      setError('Enter a valid email address.')
      return
    }
    if (usesMicrosoft(fields)) return microsoftSubmit({ fresh: !!otherAccount })
    const input = validate(fields)
    if (!input) return
    if (input.config.protocol === 'jmap') return connect(input)
    await check(input)
  }
  /**
   * Sends the user to Microsoft in their browser and waits for them to come back. Resolves to
   * nothing when the sign-in didn't finish, or when the form moved on while it was waiting.
   */
  const browserSignIn = async (address: string) => {
    const run = ++signInRun.current
    const abandoned = () => gone.current || run !== signInRun.current
    setBusy('signingIn')
    setError('')
    setTest(undefined)
    setSignInProblem(undefined)
    try {
      const started = await api.startMicrosoftSignIn(address)
      if (abandoned()) {
        void api.cancelMicrosoftSignIn(started.id).catch(() => undefined)
        return undefined
      }
      waiting.current = started.id
      setSignIn({ phase: 'waiting', ...started })
      const result = await api.finishMicrosoftSignIn(started.id)
      if (waiting.current === started.id) waiting.current = undefined
      if (abandoned()) return undefined
      if (!result.ok) {
        setSignIn({ phase: 'idle' })
        // An Outlook.com account has no administrator to ask, so being sent back is treated as
        // the person having changed their mind.
        const quiet =
          result.reason === 'cancelled' ||
          (result.reason === 'sentBack' &&
            isMicrosoftPersonalHost(latest.current.fields.outgoing.host))
        if (!quiet) setSignInProblem(result)
        setBusy(undefined)
        return undefined
      }
      const signedIn = {
        phase: 'signedIn' as const,
        grant: result.grant,
        email: result.email,
        personal: result.personal,
      }
      setSignIn(signedIn)
      return signedIn
    } catch (e) {
      if (abandoned()) return undefined
      waiting.current = undefined
      setSignIn({ phase: 'idle' })
      setError(friendlyError(e))
      setBusy(undefined)
      return undefined
    }
  }
  /**
   * Connects a Microsoft account: with the sign-in that just finished, with the one kept with
   * the connection, or after a new one in the browser. `fresh` always asks Microsoft again.
   * `continuing` carries on from a check that found the kept sign-in no longer works.
   */
  const microsoftSubmit = async (
    options: { fresh?: boolean; address?: string; continuing?: boolean } = {},
  ) => {
    if (busy && !options.continuing) return
    const address = options.address ?? email.trim()
    let signedIn = !options.fresh && signIn.phase === 'signedIn' ? signIn : undefined
    if (!signedIn && !options.fresh && mode !== 'add' && savedSettings?.microsoft)
      signedIn = {
        phase: 'signedIn',
        personal: isMicrosoftPersonalHost(fields.outgoing.host),
      }
    if (!signedIn) {
      signedIn = await browserSignIn(address)
      if (!signedIn) return
    }
    // Microsoft may have signed in another address than the one entered. The user decides.
    if (signedIn.email && !sameAddress(signedIn.email, address)) return setBusy(undefined)
    // The browser can take minutes, and the form stays usable meanwhile: what is connected is
    // what the form says now, such as whether to remember the login, not what it said then.
    const now = latest.current
    if (!usesMicrosoft(now.fields)) return setBusy(undefined)
    const input = now.validate(now.fields, signedIn, address)
    if (!input) return setBusy(undefined)
    await now.check(input)
  }
  const cancelSignIn = () => {
    if (signIn.phase === 'waiting') void api.cancelMicrosoftSignIn(signIn.id).catch(() => undefined)
  }
  /** Connects the address Microsoft signed in, in place of the one that was entered. */
  const useSignedInAddress = (address: string) => {
    setEmail(address)
    setFields((current) => ({ ...current, username: address, outgoingUsername: address }))
    void microsoftSubmit({ address })
  }
  /** IMAP checks both servers first, so a failure names the server that needs attention. */
  const check = async (input: ConnectInput) => {
    const run = ++checkRun.current
    const abandoned = () => gone.current || run !== checkRun.current
    setBusy('testing')
    setError('')
    setTest(undefined)
    try {
      const result = await api.testConnection(input)
      if (abandoned()) return
      const expired =
        result.incoming.fix === 'microsoftSignIn' || result.outgoing?.fix === 'microsoftSignIn'
      // The sign-in kept with the connection no longer works, so Microsoft is asked again.
      if (expired && input.microsoft && !input.microsoft.grant) {
        setSignIn({ phase: 'idle' })
        return void microsoftSubmit({ fresh: true, continuing: true })
      }
      setTest(result)
      if (!result.incoming.ok || (result.outgoing && !result.outgoing.ok)) {
        // A sign-in Microsoft's servers refuse is of no further use.
        if (expired) setSignIn({ phase: 'idle' })
        setBusy(undefined)
        return
      }
      pending.current = input
      const review = result.folders && folderReviewForSetup(result.folders, input.folders)
      if (review) {
        setReview(review)
        setChoices(initialFolderChoices(review))
        setBusy(undefined)
        setPhase('folders')
        return
      }
      await connect(input)
    } catch (e) {
      if (abandoned()) return
      setError(friendlyError(e))
      setBusy(undefined)
    }
  }
  /** Trusts a certificate for each server that presented it, then checks again. */
  const trust = (certificate: CertificateDetails, servers: ServerKind[]) => {
    if (busy) return
    const next = { ...fields }
    for (const kind of servers)
      next[kind] = {
        ...next[kind],
        certificate: { sha256: certificate.sha256, pem: certificate.pem },
      }
    setFields(next)
    // A Microsoft account has no password to check again with; it goes back through its sign-in.
    if (usesMicrosoft(next)) return void microsoftSubmit()
    const input = validate(next)
    if (input) void check(input)
  }

  /** The check appears at the end of a form that may be scrolled, where its outcome is needed. */
  const checkSection = useRef<HTMLElement>(null)
  useEffect(() => {
    if (busy === 'testing' || test)
      checkSection.current?.scrollIntoView({
        block: 'nearest',
        behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth',
      })
  }, [busy === 'testing', test])
  /** What the form holds now, for work that resumes after a long wait. */
  const latest = useRef({ fields, validate, check, details })
  latest.current = { fields, validate, check, details }

  const title =
    mode === 'edit'
      ? 'Edit connection'
      : mode === 'signIn'
        ? 'Sign in again'
        : welcome
          ? 'Connect your account'
          : 'Connect an account'
  /** Returns to the address, which also ends a sign-in that was made for the old one. */
  const changeAddress = () => {
    // A sign-in under way was for this address and has nothing to return to.
    signInRun.current++
    cancelSignIn()
    setSignIn({ phase: 'idle' })
    setSignInProblem(undefined)
    if (busy === 'signingIn') setBusy(undefined)
    setPhase('email')
    changed()
  }
  const accountProblem = existing?.outgoingError
    ? 'Sending unavailable: ' + existing.outgoingError
    : existing && existing.status !== 'connected'
      ? existing.error
      : undefined
  const microsoft = usesMicrosoft(fields)
  const microsoftFix = microsoft
    ? (test?.incoming.fix ?? (test?.incoming.ok ? test.outgoing?.fix : undefined))
    : undefined
  /** IMAP is switched off for the mailbox: signing in again changes nothing, checking again may. */
  const imapOff = microsoftFix === 'outlookImap' || microsoftFix === 'microsoftImapAdmin'
  /** The account Microsoft signed in, when it isn't the one being set up. */
  const otherAccount =
    signIn.phase === 'signedIn' && signIn.email && !sameAddress(signIn.email, email)
      ? signIn.email
      : undefined
  const personalMicrosoft =
    signIn.phase === 'signedIn' ? signIn.personal : isMicrosoftPersonalHost(fields.outgoing.host)
  /** A connection being edited may still hold a sign-in, which is used before asking again. */
  const keptSignIn = mode !== 'add' && !!savedSettings?.microsoft
  const shownSignIn: MicrosoftSignInState =
    signIn.phase === 'idle' && keptSignIn && !signInProblem
      ? { phase: 'signedIn', personal: personalMicrosoft }
      : signIn
  const needsMicrosoft = microsoft && (!!otherAccount || shownSignIn.phase !== 'signedIn')
  /** Something under Sign in now needs the user, who may be looking at the end of the form. */
  const signInAttention =
    microsoft && (imapOff || !!otherAccount || !!signInProblem || signIn.phase === 'waiting')
  const signInCard = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (signInAttention) signInCard.current?.scrollIntoView({ block: 'center', behavior: 'smooth' })
  }, [signInAttention, microsoftFix, otherAccount, signInProblem])
  const primaryLabel =
    phase === 'email'
      ? 'Continue'
      : phase === 'folders'
        ? mode === 'add'
          ? 'Connect account'
          : 'Save and sign in'
        : imapOff
          ? 'Check again'
          : needsMicrosoft
            ? 'Sign in with Microsoft'
            : mode === 'add'
              ? 'Connect account'
              : mode === 'edit'
                ? 'Save and sign in'
                : 'Sign in'
  const busyLabel =
    phase === 'email'
      ? 'Continue'
      : busy === 'signingIn'
        ? 'Waiting for Microsoft…'
        : busy === 'testing'
          ? 'Checking servers…'
          : 'Connecting…'
  const isBusy = discovering || !!busy
  const failed = test && (!test.incoming.ok || (test.outgoing && !test.outgoing.ok))
  const reviews = certificateReviews(test)
  const trustLabel =
    mode === 'add' ? 'Trust and connect' : mode === 'edit' ? 'Trust and save' : 'Trust and sign in'
  const google = usesGoogle(fields)
  // On the welcome screen this is the page's own heading; in settings it sits under theirs.
  const Heading = welcome ? 'h1' : 'h3'

  return (
    <form
      className={cn(
        'account-form',
        welcome
          ? // Each part of a step arrives as the step does, and the check that follows a sign-in too.
            '[&_.account-form-section]:animate-[rise-in_420ms_cubic-bezier(0.2,0.8,0.2,1)_both]'
          : 'max-w-140',
      )}
      ref={form}
      onSubmit={(e) => void submit(e)}
      noValidate
    >
      {onBack && (
        <Button
          variant="ghost"
          size="small"
          className="account-form-back -ml-2.5 text-muted"
          onClick={onBack}
        >
          <ArrowLeft size={13} />
          Back to accounts
        </Button>
      )}
      {/* The welcome screen introduces the first step itself. */}
      {!(welcome && phase === 'email') && (
        <header
          className={cn(
            'account-form-title [&_p]:text-muted [&_p]:text-[12px] [&_p]:leading-[1.6] [&_p]:mt-1.5 [&_p]:mb-0 [&_p]:mx-0 mb-2 mx-0',
            welcome
              ? 'mt-0 animate-[rise-in_420ms_cubic-bezier(0.2,0.8,0.2,1)_both] [&_p]:text-[13px]'
              : 'mt-4.5',
          )}
        >
          <Heading
            className={cn(
              'm-0 font-[550]',
              welcome
                ? 'text-[24px] tracking-[-0.7px] leading-[1.25]'
                : 'text-[20px] tracking-[-0.5px]',
            )}
          >
            {phase === 'folders' ? 'Check folders' : title}
          </Heading>
          {phase === 'email' ? (
            <p>
              Enter your email address and inlark looks up your server settings. You’ll see them
              before your password is sent anywhere.
            </p>
          ) : phase === 'folders' ? (
            <p>
              Some folders on {review && fields.incoming.host} couldn’t be confirmed. Choose where
              inlark keeps sent mail and drafts, and where Archive, Mark as spam and Move to trash
              put conversations. You can change this later.
            </p>
          ) : (
            <p className="account-form-address [&>span]:text-secondary [&>span]:[overflow-wrap:anywhere] [&_.text-action]:text-[12px] flex items-baseline gap-2.5">
              <span>{email}</span>
              {mode === 'add' && (
                <button
                  type="button"
                  className="border-0 bg-none bg-transparent text-primary text-[11px] p-0 text-left hover:underline"
                  onClick={changeAddress}
                >
                  Change
                </button>
              )}
            </p>
          )}
        </header>
      )}
      {accountProblem && phase === 'server' && (
        <div className="form-error flex gap-2 text-[11px] leading-[1.6] my-3.75 text-danger [&_svg]:shrink-0 [&_svg]:mt-[3px] account-form-problem mt-3.5 mb-0 mx-0">
          <AlertCircle size={14} />
          <span>{accountProblem}</span>
        </div>
      )}

      {phase === 'email' && (
        <section
          className={cn(
            'account-form-section pt-5.5 pb-1 px-0 [&+.account-form-section]:border-t [&+.account-form-section]:border-solid',
            '[&+.account-form-section]:border-t-border [&+.account-form-section]:mt-4.5 [&_h4]:text-[11px]',
            '[&_h4]:font-medium [&_h4]:mt-0 [&_h4]:mb-[2px] [&_h4]:mx-0 [&_h4]:text-secondary [&>.checkbox-label]:mt-4.5',
            welcome && 'pt-0',
          )}
        >
          <TextField
            label="Email address"
            type="email"
            autoFocus
            autoComplete="email"
            spellCheck={false}
            placeholder="you@example.com"
            className={
              welcome
                ? 'mt-0 [&_input]:mt-2 [&_input]:h-11 [&_input]:px-3.5 [&_input]:text-[14px] [&_input]:rounded-lg'
                : undefined
            }
            value={email}
            error={emailError}
            onChange={(e) => editAddress(e.target.value)}
          />
          <div
            className="setup-lookup flex items-center gap-2 min-h-4.5 mt-3 text-[12px] text-muted"
            role="status"
          >
            {discovering && (
              <>
                <Spinner size={12} />
                Looking up settings for {email.split('@')[1] || 'your address'}…
              </>
            )}
          </div>
        </section>
      )}

      {phase === 'server' &&
        (loadingSaved ? (
          <div
            className="setup-lookup flex items-center gap-2 min-h-4.5 mt-3 text-[12px] text-muted"
            role="status"
          >
            <Spinner size={12} />
            Loading saved settings…
          </div>
        ) : (
          <>
            <section
              className={cn(
                'account-form-section pt-5.5 pb-1 px-0 [&+.account-form-section]:border-t [&+.account-form-section]:border-solid',
                '[&+.account-form-section]:border-t-border [&+.account-form-section]:mt-4.5 [&_h4]:text-[11px]',
                '[&_h4]:font-medium [&_h4]:mt-0 [&_h4]:mb-[2px] [&_h4]:mx-0 [&_h4]:text-secondary [&>.checkbox-label]:mt-4.5',
              )}
            >
              <div className="account-form-section-heading [&_h4]:m-0 [&_.button]:-mr-2 [&_.button]:text-muted flex items-center justify-between gap-3 min-h-6.5">
                <h4>Server</h4>
                {editing ? (
                  (candidates.length > 0 || savedSettings) &&
                  mode !== 'edit' && (
                    <Button
                      variant="ghost"
                      size="small"
                      onClick={() => {
                        if (savedSettings && !candidates.length) {
                          setFields(fieldsFrom(savedSettings.config, email))
                          setOrigin({ kind: 'saved' })
                          setEditing(false)
                          setErrors({})
                          changed()
                        } else choose(origin.kind === 'candidate' ? origin.index : 0)
                      }}
                    >
                      {savedSettings && !candidates.length
                        ? 'Use saved settings'
                        : 'Use found settings'}
                    </Button>
                  )
                ) : (
                  <Button variant="ghost" size="small" onClick={() => setEditing(true)}>
                    <PenLine size={12} />
                    Edit settings
                  </Button>
                )}
              </div>
              {notice && (
                <div
                  className="form-notice flex gap-2 text-[11px] leading-[1.6] my-3.75 text-muted [&_svg]:shrink-0 [&_svg]:mt-[3px] setup-notice mt-2.5 mb-1 mx-0"
                  role="status"
                >
                  <AlertCircle size={14} />
                  <span>{notice}</span>
                </div>
              )}
              {!editing && candidates.length > 1 && (
                <div
                  className="server-options grid gap-1.5 mt-3 mb-2.5 mx-0"
                  role="radiogroup"
                  aria-label="Server settings found"
                >
                  {candidates.map((candidate, index) => (
                    <label
                      key={index}
                      className={cn(
                        'server-option flex items-center gap-2.5 min-w-0 py-2.25 px-3 border border-solid border-border-strong',
                        'rounded-lg text-[12px] text-secondary cursor-pointer transition-[border-color,background] duration-120',
                        'ease-[ease] hover:bg-hover [&.chosen]:border-primary-solid/60 [&.chosen]:bg-primary-tint [&.chosen]:text-strong',
                        '[&.chosen_.theme-radio]:shadow-[inset_0_0_0_4px_var(--accent-solid)] [&:has(input:focus-visible)]:outline-2',
                        '[&:has(input:focus-visible)]:outline-solid [&:has(input:focus-visible)]:outline-primary',
                        '[&:has(input:focus-visible)]:outline-offset-[2px]',
                        origin.kind === 'candidate' && origin.index === index && 'chosen',
                      )}
                    >
                      <input
                        type="radio"
                        className="sr-only"
                        name="server-candidate"
                        checked={origin.kind === 'candidate' && origin.index === index}
                        onChange={() => choose(index)}
                      />
                      <span
                        className="theme-radio w-3.5 h-3.5 shrink-0 rounded-full shadow-[inset_0_0_0_1px_var(--faint)] transition-[box-shadow] duration-120 ease-[ease]"
                        aria-hidden="true"
                      />
                      <span
                        className={cn(
                          'protocol-tag inline-flex items-center h-4.5 py-0 px-1.5 border border-solid border-border-strong rounded-xs',
                          'text-[10px] font-medium tracking-[0.3px] text-muted whitespace-nowrap shrink-0',
                        )}
                      >
                        {candidate.protocol.toUpperCase()}
                      </span>
                      <span className="server-option-title min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">
                        {candidateTitle(candidate)}
                      </span>
                      <span className="server-option-source ml-auto shrink-0 text-[11px] text-muted max-[700px]:hidden">
                        {sourceLabel(candidate)}
                      </span>
                    </label>
                  ))}
                </div>
              )}
              {!editing && (
                <div className="server-card mt-3 pt-3 pb-1 px-3.5 border border-solid border-border-strong rounded-lg bg-field">
                  {candidates.length < 2 && (
                    <div className="server-card-heading flex items-center gap-2.5 mb-1">
                      <span
                        className={cn(
                          'protocol-tag inline-flex items-center h-4.5 py-0 px-1.5 border border-solid border-border-strong rounded-xs',
                          'text-[10px] font-medium tracking-[0.3px] text-muted whitespace-nowrap shrink-0',
                        )}
                      >
                        {fields.protocol === 'jmap' ? 'JMAP' : 'IMAP · SMTP'}
                      </span>
                      <span className="server-card-source text-[11px] text-muted">
                        {selected
                          ? sourceLabel(selected)
                          : origin.kind === 'saved'
                            ? 'Saved settings'
                            : 'Entered manually'}
                      </span>
                    </div>
                  )}
                  <ServerSummary fields={fields} />
                </div>
              )}
              {editing && (
                <div className="server-fields [&_.form-field]:mt-3.5">
                  <div className="form-field mt-3.75 [&_input]:mt-1.5 [&_input]:text-[12px] [&_input[aria-invalid='true']]:border-danger/70">
                    <span className="form-label block mb-1.5 text-[12px] text-secondary">
                      Protocol
                    </span>
                    <SegmentedControl
                      label="Protocol"
                      value={fields.protocol}
                      options={protocolOptions}
                      onChange={(protocol) => update({ protocol })}
                    />
                  </div>
                  {fields.protocol === 'jmap' ? (
                    <TextField
                      label="Server URL"
                      type="url"
                      autoFocus={mode !== 'edit'}
                      spellCheck={false}
                      placeholder={'https://mail.' + domain}
                      value={fields.serverUrl}
                      error={errors['config.serverUrl']}
                      hint="A server address or a full JMAP session URL."
                      onChange={(e) => update({ serverUrl: e.target.value }, 'config.serverUrl')}
                    />
                  ) : (
                    (['incoming', 'outgoing'] as const).map((kind) => (
                      <fieldset
                        className="server-group [&_legend]:p-0 [&_legend]:text-[11px] [&_legend]:font-medium [&_legend]:text-secondary mt-4.5 mb-0 mx-0 p-0 border-0 min-w-0"
                        key={kind}
                      >
                        <legend>
                          {kind === 'incoming' ? 'Incoming mail · IMAP' : 'Outgoing mail · SMTP'}
                        </legend>
                        <div
                          className={cn(
                            'server-row grid grid-cols-[minmax(0,_1fr)_76px_auto] gap-[0_12px] items-start [&_.form-field]:mt-2',
                            'max-[700px]:grid-cols-[minmax(0,_1fr)_76px] max-[700px]:[&>:last-child]:col-span-full',
                          )}
                        >
                          <TextField
                            label="Server"
                            autoFocus={kind === 'incoming' && mode !== 'edit'}
                            spellCheck={false}
                            autoCapitalize="off"
                            placeholder={(kind === 'incoming' ? 'imap.' : 'smtp.') + domain}
                            value={fields[kind].host}
                            error={errors['config.' + kind + '.host']}
                            onChange={(e) => updateServer(kind, { host: e.target.value }, 'host')}
                          />
                          <TextField
                            label="Port"
                            inputMode="numeric"
                            className="port-field"
                            value={fields[kind].port}
                            error={errors['config.' + kind + '.port']}
                            onChange={(e) =>
                              updateServer(
                                kind,
                                { port: e.target.value.replace(/\D/g, '').slice(0, 5) },
                                'port',
                              )
                            }
                          />
                          <div className="form-field mt-3.75 [&_input]:mt-1.5 [&_input]:text-[12px] [&_input[aria-invalid='true']]:border-danger/70">
                            <span className="form-label block mb-1.5 text-[12px] text-secondary">
                              Security
                            </span>
                            <SegmentedControl
                              label={
                                (kind === 'incoming' ? 'Incoming' : 'Outgoing') + ' server security'
                              }
                              value={fields[kind].security}
                              options={securityOptions}
                              onChange={(security) => {
                                setSecurity(kind, security)
                                changed('config.' + kind + '.port')
                              }}
                            />
                          </div>
                        </div>
                        {fields[kind].certificate && (
                          <div className="trusted-certificate flex items-center gap-2 mt-2.5 text-[11px] text-muted">
                            <ShieldCheck size={13} className="shrink-0 text-success" />
                            <span
                              className="min-w-0 overflow-hidden text-ellipsis whitespace-nowrap"
                              title={'SHA-256 ' + fields[kind].certificate.sha256}
                            >
                              Trusted certificate{' '}
                              <span className="font-mono text-[10.5px]">
                                {shortFingerprint(fields[kind].certificate.sha256)}
                              </span>
                            </span>
                            <button
                              type="button"
                              className="shrink-0 border-0 bg-none bg-transparent text-primary text-[11px] p-0 hover:underline"
                              onClick={() => updateServer(kind, { certificate: undefined })}
                            >
                              Stop trusting
                            </button>
                          </div>
                        )}
                      </fieldset>
                    ))
                  )}
                </div>
              )}
            </section>

            <section
              className={cn(
                'account-form-section pt-5.5 pb-1 px-0 [&+.account-form-section]:border-t [&+.account-form-section]:border-solid',
                '[&+.account-form-section]:border-t-border [&+.account-form-section]:mt-4.5 [&_h4]:text-[11px]',
                '[&_h4]:font-medium [&_h4]:mt-0 [&_h4]:mb-[2px] [&_h4]:mx-0 [&_h4]:text-secondary [&>.checkbox-label]:mt-4.5',
              )}
            >
              <h4>Sign in</h4>
              {google && (
                <GoogleAppPasswordGuide
                  account={fields.username.includes('@') ? fields.username.trim() : email.trim()}
                  workspace={!isGmailAddress(email)}
                  mode={mode}
                />
              )}
              {microsoft ? (
                <div ref={signInCard}>
                  <MicrosoftSignInCard
                    account={email.trim()}
                    personal={personalMicrosoft}
                    state={shownSignIn}
                    problem={signInProblem}
                    fix={microsoftFix}
                    other={otherAccount}
                    busy={!!busy}
                    mode={mode}
                    onOpenAgain={() => {
                      if (signIn.phase === 'waiting') void api.openExternal(signIn.url)
                    }}
                    onCancel={cancelSignIn}
                    onUseOther={mode === 'add' ? useSignedInAddress : undefined}
                    onDifferentAccount={() => void microsoftSubmit({ fresh: true })}
                  />
                </div>
              ) : (
                <>
                  <div className="form-row grid grid-cols-[1fr_1fr] gap-[0_14px] items-start">
                    <TextField
                      label="Username"
                      autoComplete="username"
                      spellCheck={false}
                      autoCapitalize="off"
                      value={fields.username}
                      error={
                        errors['config.username'] ||
                        errors['config.incoming.username'] ||
                        (fields.sameLogin ? errors['config.outgoing.username'] : undefined)
                      }
                      onChange={(e) =>
                        update(
                          { username: e.target.value },
                          'config.username',
                          'config.incoming.username',
                          'config.outgoing.username',
                        )
                      }
                    />
                    <TextField
                      label={google ? 'App password' : 'Password or app password'}
                      type="password"
                      autoComplete="current-password"
                      autoFocus={!editing}
                      placeholder={google ? '16-letter app password' : 'Your password'}
                      value={password}
                      error={errors.password}
                      onChange={(e) => {
                        setPassword(e.target.value)
                        changed('password')
                      }}
                    />
                  </div>
                  {fields.protocol === 'imap' && (
                    <>
                      <label className="checkbox-label flex items-center gap-2.25 text-[12px]">
                        <Checkbox
                          checked={fields.sameLogin}
                          onCheckedChange={(sameLogin) =>
                            update({ sameLogin }, 'outgoingPassword', 'config.outgoing.username')
                          }
                        />
                        Outgoing server uses the same login
                      </label>
                      {!fields.sameLogin && (
                        <div className="form-row grid grid-cols-[1fr_1fr] gap-[0_14px] items-start">
                          <TextField
                            label="Outgoing username"
                            autoComplete="off"
                            spellCheck={false}
                            autoCapitalize="off"
                            value={fields.outgoingUsername}
                            error={errors['config.outgoing.username']}
                            onChange={(e) =>
                              update(
                                { outgoingUsername: e.target.value },
                                'config.outgoing.username',
                              )
                            }
                          />
                          <TextField
                            label="Outgoing password"
                            type="password"
                            autoComplete="off"
                            placeholder="Outgoing server password"
                            value={outgoingPassword}
                            error={errors.outgoingPassword}
                            onChange={(e) => {
                              setOutgoingPassword(e.target.value)
                              changed('outgoingPassword')
                            }}
                          />
                        </div>
                      )}
                    </>
                  )}
                  {/* The demo sends nothing anywhere, and says so below. */}
                  {!isDemo && <PasswordDestination fields={fields} app={google} />}
                </>
              )}
              <label className="checkbox-label flex items-center gap-2.25 text-[12px]">
                <Checkbox
                  checked={remember}
                  disabled={isDemo}
                  onCheckedChange={(checked) => setRemember(checked)}
                />
                {bootstrap.secureStorage
                  ? 'Remember this login in the OS keyring'
                  : 'Remember this login on this device'}
              </label>
              {!bootstrap.secureStorage && (
                <div className="form-notice flex gap-2 text-[11px] leading-[1.6] my-3.75 mx-0 text-muted [&_svg]:shrink-0 [&_svg]:mt-[3px]">
                  <LockKeyhole size={14} />
                  <span>
                    {isDemo
                      ? 'Demo accounts stay in this window and never connect to a server.'
                      : `No OS keyring is available. If you remember this login, your ${microsoft ? 'Microsoft sign-in' : 'password'} will be saved unencrypted in a file accessible to your user account. Leave the box unchecked for session-only login.`}
                  </span>
                </div>
              )}
            </section>

            {mode === 'add' && (
              <section
                className={cn(
                  'account-form-section pt-5.5 pb-1 px-0 [&+.account-form-section]:border-t [&+.account-form-section]:border-solid',
                  '[&+.account-form-section]:border-t-border [&+.account-form-section]:mt-4.5 [&_h4]:text-[11px]',
                  '[&_h4]:font-medium [&_h4]:mt-0 [&_h4]:mb-[2px] [&_h4]:mx-0 [&_h4]:text-secondary [&>.checkbox-label]:mt-4.5',
                )}
              >
                <h4>How it appears</h4>
                <div
                  className={cn(
                    'form-row grid gap-[0_14px] items-start',
                    !welcome && 'grid-cols-[1fr_1fr]',
                  )}
                >
                  {/* A label tells accounts apart, so a first account is asked for less. */}
                  {!welcome && (
                    <TextField
                      label="Label"
                      placeholder="Personal"
                      maxLength={100}
                      hint="Only you see this."
                      value={name}
                      onChange={(e) => setName(e.target.value)}
                    />
                  )}
                  <TextField
                    label="Your name"
                    placeholder="Jane Doe"
                    autoComplete="name"
                    maxLength={100}
                    value={senderName}
                    onChange={(e) => setSenderName(e.target.value)}
                    hint={
                      <>
                        Recipients see{' '}
                        <span className="sender-preview [overflow-wrap:anywhere] text-secondary">
                          {(senderName.trim() || 'your server’s name') + ' <' + email + '>'}
                        </span>
                      </>
                    }
                  />
                </div>
              </section>
            )}

            {fields.protocol === 'imap' && (busy === 'testing' || test) && (
              <section
                className={cn(
                  'account-form-section pt-5.5 pb-1 px-0 [&+.account-form-section]:border-t [&+.account-form-section]:border-solid',
                  '[&+.account-form-section]:border-t-border [&+.account-form-section]:mt-4.5 [&_h4]:text-[11px]',
                  '[&_h4]:font-medium [&_h4]:mt-0 [&_h4]:mb-[2px] [&_h4]:mx-0 [&_h4]:text-secondary [&>.checkbox-label]:mt-4.5',
                  welcome ? 'scroll-mb-24' : 'scroll-mb-4',
                )}
                aria-live="polite"
                ref={checkSection}
              >
                <h4>Connection check</h4>
                <ul className="connection-checks list-none mt-2.5 mb-0 mx-0 p-0 border border-solid border-border-strong rounded-lg">
                  <CheckRow
                    label="Incoming"
                    host={fields.incoming.host}
                    check={test?.incoming}
                    pending={busy === 'testing'}
                  />
                  <CheckRow
                    label="Outgoing"
                    host={fields.outgoing.host}
                    check={test?.outgoing}
                    pending={busy === 'testing'}
                  />
                </ul>
                {reviews.map(({ certificate, servers }) => (
                  <CertificateReview
                    key={certificate.sha256}
                    certificate={certificate}
                    host={fields[servers[0]].host}
                    servers={servers}
                    action={trustLabel}
                    disabled={isBusy}
                    onTrust={() => trust(certificate, servers)}
                  />
                ))}
                {failed && (
                  <p className="connection-check-hint mt-2.5 mb-0 mx-0 text-[11px] text-muted">
                    {reviews.length
                      ? 'Nothing was saved. No password is sent to a server until its certificate is accepted.'
                      : google
                        ? 'Nothing was saved. Check the app password, then try again.'
                        : imapOff
                          ? 'Nothing was saved yet. Follow the steps under Sign in, then check again.'
                          : microsoft
                            ? 'Nothing was saved. Sign in with Microsoft again, or check the server settings above.'
                            : 'Nothing was saved. Check the password or the server settings above, then try again.'}
                  </p>
                )}
              </section>
            )}
          </>
        ))}

      {phase === 'folders' && review && (
        <section
          className={cn(
            'account-form-section pt-5.5 pb-1 px-0 [&+.account-form-section]:border-t [&+.account-form-section]:border-solid',
            '[&+.account-form-section]:border-t-border [&+.account-form-section]:mt-4.5 [&_h4]:text-[11px]',
            '[&_h4]:font-medium [&_h4]:mt-0 [&_h4]:mb-[2px] [&_h4]:mx-0 [&_h4]:text-secondary [&>.checkbox-label]:mt-4.5',
          )}
        >
          <FolderMappingEditor
            review={review}
            value={choices}
            onChange={setChoices}
            disabled={!!busy}
          />
        </section>
      )}

      {error && (
        <div
          role="alert"
          className="form-error flex gap-2 text-[11px] leading-[1.6] my-3.75 mx-0 text-danger [&_svg]:shrink-0 [&_svg]:mt-[3px]"
        >
          <AlertCircle size={14} />
          <span>{error}</span>
        </div>
      )}
      <footer
        className={cn(
          'account-form-footer flex justify-end gap-2',
          welcome && phase === 'email'
            ? 'mt-1.5'
            : 'mt-5.5 pt-4.5 border-t border-solid border-t-border',
          // The welcome screen scrolls as a whole, so what comes next stays in reach below it.
          welcome &&
            phase !== 'email' && [
              'sticky bottom-0 z-1 pb-4.5 bg-sidebar',
              // What scrolls beneath fades out instead of being cut off mid-line.
              "before:content-[''] before:absolute before:inset-x-0 before:bottom-full before:mb-px before:h-5",
              'before:bg-linear-to-t before:from-sidebar before:to-transparent before:pointer-events-none',
            ],
        )}
      >
        {phase === 'email' && (
          <Button
            variant="ghost"
            className="account-form-manual mr-auto -ml-2.5 text-muted"
            onClick={setUpManually}
          >
            Set up manually
          </Button>
        )}
        {phase === 'folders' ? (
          <Button onClick={() => setPhase('server')} disabled={!!busy}>
            Back
          </Button>
        ) : onBack ? (
          <Button onClick={onBack}>Cancel</Button>
        ) : (
          // With no account list to return to, the way back is to the address.
          phase === 'server' && mode === 'add' && <Button onClick={changeAddress}>Back</Button>
        )}
        <Button
          type="submit"
          variant="primary"
          className={welcome && phase === 'email' ? 'min-h-9 px-3.5 text-[13px]' : undefined}
          disabled={isBusy || loadingSaved}
        >
          {isBusy ? (
            <>
              <Spinner size={14} />
              {busyLabel}
            </>
          ) : (
            <>
              {primaryLabel}
              {welcome && phase === 'email' && (
                <kbd className="-mr-1 border-white/25 text-white/85" aria-hidden="true">
                  {chordKeys('Enter').join('')}
                </kbd>
              )}
            </>
          )}
        </Button>
      </footer>
    </form>
  )
}
