import { cn } from '@inlark/ui'
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import DOMPurify from 'dompurify'
import {
  ArrowLeft,
  Archive,
  Trash2,
  Star,
  MoreHorizontal,
  ChevronUp,
  ChevronDown,
  Reply,
  ReplyAll,
  Forward,
  Download,
  ImageOff,
  ChevronRight,
  ShieldX,
  Mail,
  FileText,
  File,
  FileImage,
  FileArchive,
  FileSpreadsheet,
  FolderInput,
  Inbox,
  Paperclip,
  ShieldCheck,
  Check,
  MailMinus,
  PencilEdit,
  Lock,
  Copy,
  ExternalLink,
  Moon,
  Sun,
} from '@inlark/ui/icons'
import { Tooltip } from '@base-ui/react/tooltip'
import { Button, IconButton, Dropdown, MenuItem, Spinner } from '@inlark/ui'
import {
  friendlyError,
  isDraft,
  plainTextHtml,
  type Account,
  type Message,
  type Settings,
  type MailAction,
  type View,
} from '@inlark/core'
import { api } from './api'
import { SenderAvatar } from './SenderAvatar'
import { useResolvedTheme, token } from './theme'
import { formatBytes, longDate, messageDate, shortDate } from './mail-date'
import { AccountMark } from './AccountMark'
import { HintIconButton } from './HintIconButton'
import { actionLimit } from './account-limits'
import { ShortcutHint, useShortcutText } from './shortcuts'
import {
  emailBodyHtml,
  emailSanitizeOptions,
  inlineContentId,
  plainAlternative,
  remoteImageAccess,
  showAttachment,
} from './email-html'
import {
  darkElementLimit,
  darkenFrame,
  parseColor,
  prepareDarkImages,
  type Rgb,
} from './email-dark'
import {
  colorKey,
  defaultColors,
  publishColorSwitch,
  setColorOverrides,
  useColorOverrides,
} from './message-colors'
import { offersAction } from './view-actions'
import { SecuritySummary, WithheldBody, withheld } from './MessageSecurity'
import {
  authKey,
  authLabel,
  copyAuthValue,
  linkHost,
  runAuth,
  SwapLabel,
  useAuthCopied,
} from './auth-action'

const formatAddress = (a: { name: string; email: string }) =>
  a.name ? a.name + ' <' + a.email + '>' : a.email

function AuthAction({ message }: { message: Message }) {
  const [error, setError] = useState('')
  const candidate = message.authCandidate
  const key = authKey(message.accountId, message.id)
  const copied = useAuthCopied(key)
  useEffect(() => setError(''), [message.accountId, message.id, candidate?.value])
  if (!candidate) return null
  const label = candidate.type === 'code' ? 'code' : 'link'
  return (
    <div className="mb-5 rounded-lg border border-border bg-surface px-3.5 py-3">
      <div className="flex flex-wrap items-center gap-2.5">
        <div className="min-w-0 flex-1">
          <p className="text-muted text-[11px] mb-1">Verification {label}</p>
          <p
            className={cn(
              'text-[13px] select-text break-all',
              candidate.type === 'code' && 'font-mono tracking-wider',
            )}
          >
            {candidate.type === 'code' ? candidate.value : linkHost(candidate.value)}
          </p>
        </div>
        <Button
          size="small"
          onClick={async () => {
            setError('')
            if (!(await copyAuthValue(candidate.value, key)))
              setError(`Couldn’t copy. Select the ${label} and copy it manually.`)
          }}
        >
          {copied ? <Check size={13} className="text-success" /> : <Copy size={13} />}
          <SwapLabel showAlternate={copied} label={'Copy ' + label} alternate="Copied" />
        </Button>
        {candidate.type === 'link' && (
          <Button
            size="small"
            variant="ghost"
            onClick={async () => {
              setError('')
              if (!(await runAuth(candidate, key))) setError('Couldn’t open this link.')
            }}
          >
            <ExternalLink size={13} /> {authLabel(candidate)}
          </Button>
        )}
      </div>
      {candidate.type === 'link' && (
        <p className="mt-2 text-muted text-[11px] break-all select-text">{candidate.value}</p>
      )}
      {error && (
        <p role="status" className="mt-2 text-muted text-[12px]">
          {error}
        </p>
      )}
    </div>
  )
}

/**
 * Mail that paints its own backgrounds, lays itself out with tables, or carries images (logos
 * are usually drawn for white) is shown on white paper, as its sender designed it. Everything
 * else adopts the app theme, so a short note reads like part of the app.
 */
const hasOwnStyling = (root: DocumentFragment) =>
  !!root.querySelector('[bgcolor],[background],table table,img') ||
  [...root.querySelectorAll('[style]')].some((element) =>
    /(?:^|;)\s*background(?:-color|-image)?\s*:/i.test(element.getAttribute('style') || ''),
  )
const luminance = (color: string) => {
  const [r, g, b] = (color.match(/[\d.]+/g) || []).slice(0, 3).map((value) => {
    const channel = Number(value) / 255
    return channel <= 0.03928 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4
  })
  return r === undefined ? null : 0.2126 * r + 0.7152 * g + 0.0722 * b
}
/** Sender text colours stay unless they would be hard to read on the theme background. */
const softenColors = (doc: Document, background: string) => {
  const base = luminance(background)
  if (base === null) return
  for (const element of doc.body.querySelectorAll<HTMLElement>('[style*="color"],font[color]')) {
    const value = luminance(getComputedStyle(element).color)
    if (value === null) continue
    const contrast = (Math.max(base, value) + 0.05) / (Math.min(base, value) + 0.05)
    if (contrast < 3.2) {
      element.style.color = 'inherit'
      element.removeAttribute('color')
    }
  }
}
const fontStack = "Inter,-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif"
const paperStyles =
  'html,body{margin:0;background:#fff;color:#24262b;font:16px/1.75 ' +
  fontStack +
  ';overflow-wrap:anywhere}body{padding:22px 24px 26px}p{margin:0 0 16px}a{color:#5a4fb0}blockquote{margin:16px 0;padding-left:16px;border-left:2px solid #d5d5dc;color:#5d6068}hr{border:0;border-top:1px solid #e3e3e8;margin:24px 0}summary{color:#70737d}summary:hover{background:#f0f0f3}'
const adaptiveStyles = (theme: 'light' | 'dark') =>
  'html,body{margin:0;background:transparent;color:' +
  token('--text') +
  ';font:15px/1.7 ' +
  fontStack +
  ';overflow-wrap:anywhere;color-scheme:' +
  theme +
  '}body{padding:2px 0 4px}p{margin:0 0 14px}a{color:' +
  token('--accent') +
  ';text-decoration:underline;text-decoration-color:' +
  token('--border-strong') +
  ';text-underline-offset:3px}a:hover{text-decoration-color:currentColor}blockquote{margin:14px 0;padding-left:14px;border-left:2px solid ' +
  token('--border-strong') +
  ';color:' +
  token('--muted') +
  '}hr{border:0;border-top:1px solid ' +
  token('--border-strong') +
  ';margin:22px 0}summary{color:' +
  token('--muted') +
  ';border-color:' +
  token('--border-strong') +
  '}summary:hover{color:' +
  token('--text') +
  '}::selection{background:' +
  token('--accent') +
  '44}'
const sharedStyles =
  'img{max-width:100%;height:auto}table{max-width:100%}pre{white-space:pre-wrap}details{margin-top:14px}summary{display:inline-flex;align-items:center;height:18px;padding:0 8px;border:1px solid #d5d5dc;border-radius:9px;cursor:pointer;font-size:11px;letter-spacing:1px;list-style:none;user-select:none}summary::-webkit-details-marker{display:none}details[open]>summary{margin-bottom:10px}'
/** Designed email in dark colours sits on the app's surface, like the paper it replaces. */
const darkPaper = (): Rgb => parseColor(token('--surface')) ?? { r: 30, g: 30, b: 32 }

export function EmailBody({
  message,
  remoteImages,
  loading = false,
  darkColors = false,
  onColorSwitchable,
  onLinkHover,
  onMailto,
  onUnlock,
  onOpenEncryption,
  onFindKey,
}: {
  message: Message
  remoteImages: boolean
  /** The message body is still being fetched; show its shape instead of the preview. */
  loading?: boolean
  /** Show a designed email in dark colours rather than on white, while the app is dark. */
  darkColors?: boolean
  /** Whether this email's colours can be switched: a designed email, shown in a dark app. */
  onColorSwitchable?: (switchable: boolean) => void
  onLinkHover?: (href: string | null) => void
  onMailto?: (url: string) => void
  /** Unlocks encryption keys, so an encrypted message can be read. */
  onUnlock?: () => void
  onOpenEncryption?: () => void
  /** Opens the keys of a sender whose signature couldn't be checked. */
  onFindKey?: (email: string) => void
}) {
  const frame = useRef<HTMLIFrameElement>(null)
  const observer = useRef<ResizeObserver | null>(null)
  const linkedDocument = useRef<Document | null>(null)
  const writtenSource = useRef<string | null>(null)
  const [source, setSource] = useState('')
  const [adaptive, setAdaptive] = useState(false)
  const adaptiveFrame = useRef(false)
  const [remoteConsentMessage, setRemoteConsentMessage] = useState<string | null>(null)
  const { scope: consentScope, mode: imageMode } = remoteImageAccess(
    message,
    remoteImages,
    remoteConsentMessage,
  )
  const bodyWithheld = withheld(message.security)
  useEffect(() => setRemoteConsentMessage(null), [consentScope, bodyWithheld])
  const alternative = useMemo(() => plainAlternative(message), [message.text, message.html])
  const fallback =
    alternative || message.preview?.trim() || 'No readable message body is available.'
  const [blocked, setBlocked] = useState(false)
  const [frameReady, setFrameReady] = useState(false)
  const [renderIssue, setRenderIssue] = useState<string | null>(null)
  const [copyStatus, setCopyStatus] = useState('')
  const theme = useResolvedTheme()
  const hover = useRef(onLinkHover)
  hover.current = onLinkHover
  const mailto = useRef(onMailto)
  mailto.current = onMailto
  const wantsDark = useRef(darkColors)
  wantsDark.current = darkColors
  const reportSwitchable = useRef(onColorSwitchable)
  reportSwitchable.current = onColorSwitchable
  const switchable = useRef(false)
  /** Puts the sender's colours back while the email is shown in dark colours. */
  const restoreColors = useRef<(() => void) | null>(null)
  const [darkened, setDarkened] = useState(false)
  const syncColors = (doc: Document) => {
    const dark = switchable.current && wantsDark.current
    try {
      if (dark && !restoreColors.current) restoreColors.current = darkenFrame(doc, darkPaper())
      else if (!dark && restoreColors.current) {
        restoreColors.current()
        restoreColors.current = null
      }
    } catch (cause) {
      // The email stays as sent rather than half converted; darkenFrame has already restored it.
      restoreColors.current = null
      console.error('Could not show the email in dark colors.', cause)
    }
    setDarkened(!!restoreColors.current)
  }
  const describeIssue = (stage: string, error: string, currentSource = source) =>
    message.security?.encrypted
      ? JSON.stringify({
          stage,
          encrypted: true,
          error: 'Encrypted message rendering failed. Content is excluded from diagnostics.',
        })
      : JSON.stringify(
          {
            stage,
            error,
            htmlChars: message.html?.length ?? 0,
            textChars: message.text?.length ?? 0,
            sourceChars: currentSource.length,
            sourceWritten: writtenSource.current === currentSource,
            frame: (() => {
              try {
                const doc = frame.current?.contentDocument
                return {
                  present: !!frame.current,
                  documentAccessible: !!doc,
                  documentKind: doc?.URL.startsWith('blob:')
                    ? 'blob'
                    : doc?.URL.startsWith('about:')
                      ? doc.URL
                      : doc
                        ? 'other'
                        : null,
                  readyState: doc?.readyState ?? null,
                  bodyPresent: !!doc?.body,
                  bodyTextChars: doc?.body?.textContent?.length ?? null,
                  bodyHtmlChars: doc?.body?.innerHTML.length ?? null,
                }
              } catch (cause) {
                return {
                  inspectionError:
                    cause instanceof Error ? `${cause.name}: ${cause.message}` : String(cause),
                }
              }
            })(),
          },
          null,
          2,
        )
  useEffect(() => {
    let active = true
    const run = async () => {
      const template = document.createElement('template')
      template.innerHTML = DOMPurify.sanitize(emailBodyHtml(message), emailSanitizeOptions)
      const imageOnly = !template.content.textContent?.trim()
      const imageJobs = [...template.content.querySelectorAll('img')].map(async (image) => {
        const original = image.getAttribute('src')?.trim() || ''
        image.removeAttribute('src')
        if (
          image.hidden ||
          image.style.display === 'none' ||
          image.style.visibility === 'hidden' ||
          (image.style.width === '1px' && image.style.height === '1px') ||
          (image.getAttribute('width') === '1' && image.getAttribute('height') === '1')
        ) {
          image.remove()
          return
        }
        image.setAttribute('referrerpolicy', 'no-referrer')
        image.style.maxWidth = '100%'
        try {
          const cid = inlineContentId(original)
          if (cid) {
            const attachment = message.attachments?.find(
              (a) => a.cid?.replace(/^<|>$/g, '') === cid,
            )
            if (attachment) image.src = await api.inlineImage(message.accountId, attachment)
            else image.replaceWith(document.createTextNode(image.alt || ''))
          } else if (/^https?:/i.test(original) && imageMode !== 'blocked') {
            const source = await api.remoteImage(
              original,
              imageMode === 'automatic' ? undefined : imageMode,
            )
            if (source) image.src = source
            else image.replaceWith(document.createTextNode(image.alt || ''))
          } else {
            if (/^https?:/i.test(original) && active) setBlocked(true)
            image.replaceWith(document.createTextNode(image.alt || ''))
          }
        } catch {
          image.replaceWith(document.createTextNode(image.alt || ''))
        }
      })
      // Tracking pixels were removed synchronously above, so they do not count as images.
      const ownStyling = hasOwnStyling(template.content)
      // Keep the template intact while images load. A message may consist solely of an image.
      const content = () => {
        if (!imageOnly || template.content.querySelector('img[src]')) return template.innerHTML
        if (!alternative && template.content.textContent?.trim()) return template.innerHTML
        return DOMPurify.sanitize(plainTextHtml(fallback))
      }
      const html = () =>
        '<!doctype html><html><head><meta charset="utf-8"><meta name="color-scheme" content="' +
        (ownStyling ? 'light' : theme) +
        '"><meta http-equiv="Content-Security-Policy" content="default-src \'none\'; img-src data: blob:; style-src \'unsafe-inline\'; base-uri \'none\'; form-action \'none\'"><meta name="referrer" content="no-referrer"><style>' +
        sharedStyles +
        (ownStyling ? paperStyles : adaptiveStyles(theme)) +
        '</style></head><body>' +
        content() +
        '</body></html>'
      for (const quote of template.content.querySelectorAll('blockquote')) {
        const details = document.createElement('details'),
          summary = document.createElement('summary')
        summary.textContent = '•••'
        summary.title = 'Show quoted text'
        details.append(summary)
        quote.replaceWith(details)
        details.append(quote)
      }
      if (active) {
        adaptiveFrame.current = !ownStyling
        setAdaptive(!ownStyling)
        setSource(html())
      }
      await Promise.allSettled(imageJobs)
      // Recolour logos before the email shows them, so they never flash dark-on-dark. Emails too
      // large to switch are skipped, and the work stops once this email is no longer shown.
      if (
        ownStyling &&
        theme === 'dark' &&
        wantsDark.current &&
        template.content.querySelectorAll('*').length <= darkElementLimit
      )
        await prepareDarkImages(
          [...template.content.querySelectorAll('img')].map((image) => image.getAttribute('src')),
          darkPaper(),
          () => active && wantsDark.current,
        )
      if (active) setSource(html())
    }
    setBlocked(false)
    setFrameReady(false)
    setRenderIssue(null)
    setCopyStatus('')
    writtenSource.current = null
    setSource('')
    if (loading || bodyWithheld) return
    void run().catch((cause: unknown) => {
      if (!active) return
      const error =
        cause instanceof Error ? (cause.stack ?? `${cause.name}: ${cause.message}`) : String(cause)
      setRenderIssue(describeIssue('Preparing HTML', error))
    })
    return () => {
      active = false
    }
  }, [consentScope, message.html, message.text, fallback, imageMode, theme, loading, bodyWithheld])
  useEffect(() => {
    if (!source || frameReady || renderIssue) return
    const timeout = window.setTimeout(() => {
      setRenderIssue(
        (current) =>
          current ??
          describeIssue('Loading HTML frame', 'No readable frame content after 3 seconds.', source),
      )
    }, 3000)
    return () => window.clearTimeout(timeout)
  }, [source, frameReady, renderIssue])
  const resizeFrame = () => {
    try {
      const element = frame.current
      const body = element?.contentDocument?.body
      if (element && body)
        element.style.height = Math.min(30000, Math.max(80, body.scrollHeight + 8)) + 'px'
    } catch (cause) {
      setFrameReady(false)
      const error =
        cause instanceof Error ? (cause.stack ?? `${cause.name}: ${cause.message}`) : String(cause)
      setRenderIssue(describeIssue('Resizing HTML frame', error))
    }
  }
  const onFrameLoad = () => {
    observer.current?.disconnect()
    if (!source || writtenSource.current !== source) return
    try {
      const doc = frame.current?.contentDocument
      if (!doc?.body) {
        setFrameReady(false)
        setRenderIssue(
          describeIssue('Loading HTML frame', 'The frame loaded without an accessible body.'),
        )
        return
      }
      const hasContent = !!(doc.body.textContent?.trim() || doc.body.querySelector('img'))
      setFrameReady(hasContent)
      if (!hasContent) {
        setRenderIssue(
          describeIssue(
            'Loading HTML frame',
            'The frame body contains no readable text or images.',
          ),
        )
        return
      }
      setRenderIssue(null)
      if (adaptiveFrame.current) softenColors(doc, getComputedStyle(document.body).backgroundColor)
      // Simple notes already follow the theme; only designed email has colours to switch.
      switchable.current =
        !adaptiveFrame.current &&
        theme === 'dark' &&
        doc.body.getElementsByTagName('*').length <= darkElementLimit
      reportSwitchable.current?.(switchable.current)
      syncColors(doc)
      resizeFrame()
      observer.current = new ResizeObserver(resizeFrame)
      observer.current.observe(doc.body)
      if (linkedDocument.current !== doc) {
        linkedDocument.current = doc
        doc.addEventListener('click', (event) => {
          const link = (event.target as Element).closest('a')
          if (link) {
            event.preventDefault()
            const href = link.getAttribute('href')
            if (!href || href.startsWith('#')) return
            if (/^mailto:/i.test(href) && mailto.current) mailto.current(href)
            else void api.openExternal(href).catch(() => {})
          }
        })
        doc.addEventListener('mouseover', (event) => {
          const href = (event.target as Element).closest?.('a')?.getAttribute('href')
          hover.current?.(href && !href.startsWith('#') ? href : null)
        })
        doc.addEventListener('mouseleave', () => hover.current?.(null))
        // Copy the sender's colours, not the dark ones, so pasted text reads on a light page. The
        // browser copies after this listener returns; the dark colours return before next paint.
        doc.addEventListener('copy', () => {
          if (!restoreColors.current) return
          restoreColors.current()
          restoreColors.current = null
          requestAnimationFrame(() => {
            if (frame.current?.contentDocument === doc) syncColors(doc)
          })
        })
        // Keep app shortcuts working after clicking into the message body.
        doc.addEventListener('keydown', (event) => {
          const forwarded = new KeyboardEvent('keydown', {
            key: event.key,
            code: event.code,
            shiftKey: event.shiftKey,
            ctrlKey: event.ctrlKey,
            altKey: event.altKey,
            metaKey: event.metaKey,
            repeat: event.repeat,
            bubbles: true,
            cancelable: true,
          })
          document.dispatchEvent(forwarded)
          if (forwarded.defaultPrevented) event.preventDefault()
        })
      }
    } catch (cause) {
      setFrameReady(false)
      const error =
        cause instanceof Error ? (cause.stack ?? `${cause.name}: ${cause.message}`) : String(cause)
      setRenderIssue(describeIssue('Inspecting HTML frame', error))
    }
  }
  useLayoutEffect(() => {
    if (!source) {
      observer.current?.disconnect()
      return
    }
    // A refreshed body can produce identical HTML after preparation reset the frame.
    if (writtenSource.current === source) return
    try {
      const doc = frame.current?.contentDocument
      if (!doc) {
        setRenderIssue(
          describeIssue('Writing HTML frame', 'The blank frame document is inaccessible.', source),
        )
        return
      }
      observer.current?.disconnect()
      setFrameReady(false)
      setRenderIssue(null)
      writtenSource.current = null
      linkedDocument.current = null
      // The elements a dark conversion changed are about to be replaced; restoring also stops
      // any image work it still has queued.
      restoreColors.current?.()
      restoreColors.current = null
      doc.open()
      doc.write(source)
      doc.close()
      writtenSource.current = source
      onFrameLoad()
    } catch (cause) {
      setFrameReady(false)
      const error =
        cause instanceof Error ? (cause.stack ?? `${cause.name}: ${cause.message}`) : String(cause)
      setRenderIssue(describeIssue('Writing HTML frame', error, source))
    }
  }, [source, frameReady])
  useLayoutEffect(() => {
    if (frameReady) resizeFrame()
  }, [frameReady, source])
  // Switching colours changes the email in place, so its height and scroll position stay put.
  useLayoutEffect(() => {
    const doc = frame.current?.contentDocument
    if (frameReady && doc?.body && writtenSource.current === source) syncColors(doc)
  }, [darkColors])
  useEffect(
    () => () => {
      observer.current?.disconnect()
      // Stops image work queued for dark colours once the email is no longer shown.
      restoreColors.current?.()
      restoreColors.current = null
    },
    [],
  )
  if (message.security && withheld(message.security) && !loading)
    return (
      <WithheldBody
        security={message.security}
        onUnlock={onUnlock}
        onOpenEncryption={onOpenEncryption}
      />
    )
  return (
    <>
      {message.security && !withheld(message.security) && (
        <SecuritySummary message={message} onFindKey={onFindKey} />
      )}
      {blocked && (
        <div className="image-notice flex gap-1.75 items-center text-muted text-[11px] pt-2 pb-4.25 px-0">
          <ImageOff size={13} />
          <span>
            {message.security?.encrypted
              ? 'Remote images are blocked in encrypted mail, since loading them can show the sender when you read it.'
              : 'Remote images are off. Loading them can show the sender when you read this message.'}
          </span>
          <Button
            size="small"
            variant="ghost"
            className="ml-auto -my-1"
            onClick={() => setRemoteConsentMessage(consentScope)}
          >
            Load images
          </Button>
        </div>
      )}
      {source && (
        <iframe
          ref={frame}
          title={'Message from ' + (message.from[0]?.name || message.from[0]?.email || 'sender')}
          sandbox="allow-same-origin"
          className={cn(
            'email-frame [color-scheme:light] w-full border-0 block min-h-10',
            adaptive
              ? 'email-frame-adaptive [color-scheme:inherit] bg-transparent rounded-none'
              : darkened
                ? 'email-frame-dark bg-surface rounded-lg'
                : 'bg-white rounded-lg',
          )}
          referrerPolicy="no-referrer"
          onLoad={onFrameLoad}
          onError={() => {
            setFrameReady(false)
            setRenderIssue(describeIssue('Loading HTML frame', 'The frame emitted an error event.'))
          }}
          style={{ display: frameReady ? 'block' : 'none' }}
        />
      )}
      {loading && (
        <div
          className={cn(
            'body-skeleton [&_span]:block [&_span]:h-2.5 [&_span]:rounded-sm',
            '[&_span]:bg-[linear-gradient(_90deg,_var(--skeleton)_0%,_color-mix(in_srgb,_var(--skeleton)_45%,_transparent)_50%,_var(--skeleton)_100%_)]',
            '[&_span]:[background-size:200%_100%] [&_span]:animate-[shimmer_1.4s_ease-in-out_infinite]',
            '[&_span:nth-child(1)]:w-[32%] [&_span:nth-child(2)]:w-[92%] [&_span:nth-child(3)]:w-[84%]',
            '[&_span:nth-child(4)]:w-[58%] grid gap-3 pt-1.5 pb-2.5 px-0',
          )}
          aria-label="Loading message"
          role="status"
        >
          <span />
          <span />
          <span />
          <span />
        </div>
      )}
      {!frameReady && !loading && (
        <>
          <div className="email-fallback font-sans text-[15px] leading-[1.7] [overflow-wrap:anywhere] pt-[2px] pb-1 px-0 text-foreground whitespace-pre-wrap">
            {fallback}
          </div>
          {renderIssue && (
            <details
              className={cn(
                'email-render-details [&_summary]:cursor-pointer [&_p]:my-2 [&_p]:mx-0 [&_pre]:max-h-55 [&_pre]:p-3',
                '[&_pre]:overflow-auto [&_pre]:border [&_pre]:border-solid [&_pre]:border-border [&_pre]:rounded-md',
                '[&_pre]:select-text [&_pre]:whitespace-pre-wrap [&_button]:mr-2.5 [&_button]:py-1.25 [&_button]:px-2',
                '[&_button]:border [&_button]:border-solid [&_button]:border-border [&_button]:rounded-sm',
                '[&_button]:bg-transparent [&_button]:text-inherit [&_button]:cursor-pointer mt-3 text-muted text-[12px]',
              )}
            >
              <summary>HTML rendering details</summary>
              <p>
                Review these details before sharing them. Error text can contain message
                information.
              </p>
              <pre>{renderIssue}</pre>
              <button
                type="button"
                onClick={() => {
                  void navigator.clipboard.writeText(renderIssue).then(
                    () => setCopyStatus('Copied render details.'),
                    () => setCopyStatus('Could not copy. Select the details above instead.'),
                  )
                }}
              >
                Copy render details
              </button>
              {copyStatus && <span role="status">{copyStatus}</span>}
            </details>
          )}
        </>
      )}
    </>
  )
}
interface ReaderProps {
  messages: Message[]
  account: Account
  settings: Settings
  /** Where the conversation was opened from, which decides the actions worth offering. */
  view: View
  backLabel: string
  busy: boolean
  onBack: () => void
  onPrevious?: () => void
  onNext?: () => void
  position?: string
  onAction: (action: MailAction) => void
  onMove: () => void
  onReply: (message: Message, kind: 'reply' | 'replyAll' | 'forward') => void
  onEditDraft: (message: Message) => void
  onDiscardDraft: (message: Message) => void
  notify: (message: string, tone?: 'error' | 'info') => void
  onMailto: (url: string) => void
  /** Set when the conversation comes from a mailing list that can be left. */
  unsubscribe?: UnsubscribeState
  onUnsubscribe: () => void
  /** Messages are list summaries while the full conversation loads. */
  loading?: boolean
  onUnlock?: () => void
  onOpenEncryption?: () => void
  /** Opens the keys of a sender whose signature couldn't be checked. */
  onFindKey?: (email: string) => void
  /** Emails were switched to their white background by hand: the button, menu or shortcut. */
  onSwitchedToLight?: () => void
}
export type UnsubscribeState = 'available' | 'pending' | 'done'
const unsubscribeLabels = {
  available: 'Unsubscribe',
  pending: 'Unsubscribing…',
  done: 'Unsubscribed',
} satisfies Record<UnsubscribeState, string>
function UnsubscribeButton({ state, onClick }: { state: UnsubscribeState; onClick: () => void }) {
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        render={
          <Button
            variant="ghost"
            className={cn(
              'unsubscribe-button h-8 shrink-0 gap-1.5 py-0 pr-2.5 pl-2 disabled:opacity-100',
              '@max-[580px]/mail:w-8 @max-[580px]/mail:p-1.25 @max-[580px]/mail:[&_span]:hidden',
              'unsubscribe-' + state,
              state === 'pending' ? 'text-muted' : state === 'done' ? 'text-success' : '',
            )}
            aria-label={
              state === 'available'
                ? 'Unsubscribe from this mailing list'
                : unsubscribeLabels[state]
            }
            aria-busy={state === 'pending'}
            disabled={state !== 'available'}
            onClick={onClick}
          />
        }
      >
        {state === 'pending' ? (
          <Spinner size={15} />
        ) : state === 'done' ? (
          <Check size={15} />
        ) : (
          <MailMinus size={15} />
        )}
        <span>{unsubscribeLabels[state]}</span>
      </Tooltip.Trigger>
      <Tooltip.Portal>
        <Tooltip.Positioner sideOffset={7}>
          <Tooltip.Popup className="tooltip flex gap-3 items-center py-1.5 px-2.25 bg-raised border border-solid border-border-strong rounded-md text-[11px] shadow-popup z-200">
            Unsubscribe from this mailing list
            <ShortcutHint id="unsubscribe" />
          </Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  )
}
const attachmentIcon = (type: string, name: string) =>
  type.startsWith('image/')
    ? FileImage
    : /zip|compressed|tar|gzip|x-7z|rar/.test(type) || /\.(zip|tar|gz|7z|rar)$/i.test(name)
      ? FileArchive
      : /spreadsheet|excel|csv/.test(type) || /\.(xlsx?|csv|ods)$/i.test(name)
        ? FileSpreadsheet
        : type === 'application/pdf' || /^text\//.test(type) || /word|document/.test(type)
          ? FileText
          : File
const extension = (name: string) => {
  const match = /\.([a-z0-9]{1,5})$/i.exec(name)
  return match ? match[1].toUpperCase() : 'File'
}
export function Reader({
  messages,
  account,
  settings,
  view,
  backLabel,
  busy,
  onBack,
  onPrevious,
  onNext,
  position,
  onAction,
  onMove,
  onReply,
  onEditDraft,
  onDiscardDraft,
  notify,
  onMailto,
  unsubscribe,
  onUnsubscribe,
  loading = false,
  onUnlock,
  onOpenEncryption,
  onFindKey,
  onSwitchedToLight,
}: ReaderProps) {
  const keys = useShortcutText()
  // Unsent drafts sit below the conversation they would continue, never among what was said.
  const history = messages.filter((m) => !isDraft(m))
  const drafts = messages.filter(isDraft)
  const last = history.at(-1)
  const initiallyExpanded = () =>
    new Set(
      messages
        .filter((m) => !m.keywords.$seen || isDraft(m))
        .map((m) => m.id)
        .concat(last?.id || ''),
    )
  const [expanded, setExpanded] = useState<Set<string>>(initiallyExpanded)
  const [details, setDetails] = useState<Set<string>>(new Set())
  const [link, setLink] = useState<string | null>(null)
  const messageIds = messages.map((m) => m.id).join()
  const firstIds = useRef(messageIds)
  useEffect(() => {
    // A newly arrived reply (or the full thread replacing its summary) opens unread messages.
    if (firstIds.current !== messageIds) {
      firstIds.current = messageIds
      setExpanded(initiallyExpanded())
    }
  }, [messageIds])
  const scroller = useRef<HTMLDivElement>(null)
  useEffect(() => {
    // Space, Page Up/Down, Home and End scroll the conversation without clicking into it first.
    // Never take focus from a field or dialog, e.g. when a notification opens a conversation.
    const active = document.activeElement
    if (!active?.closest('[role="dialog"], input, textarea, [contenteditable="true"]'))
      scroller.current?.focus({ preventScroll: true })
  }, [])
  const starred = messages.some((m) => m.keywords.$flagged)
  const moveLimit = actionLimit(account, 'move')
  const destroyLimit = actionLimit(account, 'destroy')
  const toggle = (id: string, setter: typeof setExpanded) =>
    setter((current) => {
      const next = new Set(current)
      next.has(id) ? next.delete(id) : next.add(id)
      return next
    })
  const [showAll, setShowAll] = useState(false)
  // Designed emails can each be shown in dark colours or on their white background.
  const theme = useResolvedTheme()
  const overrides = useColorOverrides()
  const [switchable, setSwitchable] = useState<ReadonlySet<string>>(() => new Set())
  const markSwitchable = (key: string, value: boolean) =>
    setSwitchable((current) => {
      if (current.has(key) === value) return current
      const next = new Set(current)
      if (value) next.add(key)
      else next.delete(key)
      return next
    })
  const colorsOf = (message: Message) => overrides.get(colorKey(message)) ?? defaultColors(settings)
  const canSwitch = (message: Message) => theme === 'dark' && switchable.has(colorKey(message))
  // The shortcut and the menu act on every expanded email; usually that is just the latest one.
  const switchTargets = messages.filter(
    (m) => (expanded.has(m.id) || messages.length === 1) && canSwitch(m),
  )
  const showingDark = switchTargets.some((m) => colorsOf(m) === 'dark')
  /** One switch by hand, however many emails it covers. */
  const switchTo = (targets: Message[], colors: 'light' | 'dark') => {
    setColorOverrides(targets.map(colorKey), colors)
    if (colors === 'light') onSwitchedToLight?.()
  }
  const switchColors = () => switchTo(switchTargets, showingDark ? 'light' : 'dark')
  const latestSwitch = useRef(switchColors)
  latestSwitch.current = switchColors
  const offersSwitch = switchTargets.length > 0
  useEffect(() => {
    publishColorSwitch(
      offersSwitch ? { dark: showingDark, toggle: () => latestSwitch.current() } : null,
    )
  }, [offersSwitch, showingDark])
  useEffect(() => () => publishColorSwitch(null), [])
  const newest = last || drafts.at(-1)
  if (!newest) return null
  // Long threads show their first message and the latest few; the middle folds into one row.
  const folded =
    !showAll && history.length > 4
      ? history.slice(1, -2).filter((m) => !expanded.has(m.id) || m.id === last?.id)
      : []
  const foldedIds = new Set(folded.length > 1 ? folded.map((m) => m.id) : [])
  const participants = [
    ...new Set(history.flatMap((m) => m.from.map((a) => a.name || a.email.split('@')[0]))),
  ]
  return (
    <div className="reader-page flex-1 flex flex-col min-h-0 relative">
      <div
        className={cn(
          'reader-toolbar flex h-13 shrink-0 items-center gap-1 border-b border-border px-5',
          '[&_.button-icon]:size-8 [&_.button-icon]:shrink-0 [&_.button-icon[data-popup-open]]:bg-hover',
          '@max-[680px]/mail:gap-0.5 @max-[680px]/mail:px-4 @max-[680px]/mail:[&_.button-icon]:size-7.25',
          '@max-[440px]/mail:px-2.5 @max-[440px]/mail:[&>.toolbar-divider]:mx-0.5',
        )}
      >
        <Button
          variant="ghost"
          className="reader-back -ml-1.5 min-w-9 max-w-45 text-[13px] @max-[680px]/mail:px-2"
          aria-label={'Back to ' + backLabel.toLowerCase()}
          onClick={onBack}
          title={'Back' + (keys('back') ? ' · ' + keys('back') : '')}
        >
          <ArrowLeft size={17} />
          <span className="truncate @max-[680px]/mail:hidden">{backLabel}</span>
        </Button>
        <span className="toolbar-divider w-[1px] h-4.25 bg-border-strong my-0 mx-1" />
        {offersAction(view, 'archive') && (
          <HintIconButton
            disabled={busy}
            label="Archive"
            shortcut={keys('archive')}
            hint={moveLimit}
            onClick={() => onAction('archive')}
          >
            <Archive size={17} />
          </HintIconButton>
        )}
        {offersAction(view, 'trash') && (
          <HintIconButton
            disabled={busy}
            label="Move to trash"
            shortcut={keys('trash')}
            hint={moveLimit}
            onClick={() => onAction('trash')}
          >
            <Trash2 size={17} />
          </HintIconButton>
        )}
        <IconButton
          disabled={busy}
          label="Mark as unread"
          shortcut={keys('unread')}
          onClick={() => onAction('unread')}
        >
          <Mail size={17} />
        </IconButton>
        <IconButton
          disabled={busy}
          aria-pressed={starred}
          label={starred ? 'Remove star' : 'Star conversation'}
          shortcut={keys('star')}
          onClick={() => onAction(starred ? 'unstar' : 'star')}
        >
          <Star size={17} className={cn(starred && 'starred [&:is(svg)]:fill-current text-star')} />
        </IconButton>
        <Dropdown
          trigger={
            <Button
              variant="ghost"
              size="icon"
              disabled={busy}
              aria-label="More conversation actions"
            >
              <MoreHorizontal size={17} />
            </Button>
          }
        >
          <MenuItem onClick={onMove} disabled={!!moveLimit}>
            <FolderInput size={14} />
            Move to folder
            <ShortcutHint id="move" className="menu-shortcut ml-auto" />
          </MenuItem>
          {offersAction(view, 'spam') && (
            <MenuItem onClick={() => onAction('spam')} disabled={!!moveLimit}>
              <ShieldX size={14} />
              Mark as spam
              <ShortcutHint id="spam" className="menu-shortcut ml-auto" />
            </MenuItem>
          )}
          {offersAction(view, 'notSpam') && (
            <MenuItem onClick={() => onAction('notSpam')} disabled={!!moveLimit}>
              <ShieldCheck size={14} />
              Not spam
              <ShortcutHint id="notSpam" className="menu-shortcut ml-auto" />
            </MenuItem>
          )}
          {offersAction(view, 'restore') && (
            <MenuItem onClick={() => onAction('restore')} disabled={!!moveLimit}>
              <Inbox size={14} />
              Restore to inbox
              <ShortcutHint id="restore" className="menu-shortcut ml-auto" />
            </MenuItem>
          )}
          {offersSwitch && (
            <MenuItem onClick={switchColors}>
              {showingDark ? <Sun size={14} /> : <Moon size={14} />}
              {showingDark ? 'Show with light background' : 'Show in dark colors'}
              <ShortcutHint id="messageColors" className="menu-shortcut ml-auto" />
            </MenuItem>
          )}
          {offersAction(view, 'destroy') && (
            <MenuItem danger onClick={() => onAction('destroy')} disabled={!!destroyLimit}>
              <Trash2 size={14} />
              Delete permanently
            </MenuItem>
          )}
          {[...new Set([moveLimit, offersAction(view, 'destroy') && destroyLimit])]
            .filter(Boolean)
            .map((reason) => (
              <p
                className="menu-note max-w-60 mt-1 mb-0 mx-0 pt-1.75 pb-1.25 px-2.5 border-t border-solid border-t-border text-[11px] leading-[1.5] text-muted"
                key={String(reason)}
              >
                {reason}
              </p>
            ))}
        </Dropdown>
        {unsubscribe && (
          <>
            <span className="toolbar-divider w-[1px] h-4.25 bg-border-strong my-0 mx-1" />
            <UnsubscribeButton state={unsubscribe} onClick={onUnsubscribe} />
          </>
        )}
        <div
          className={cn(
            'reader-navigation ml-auto flex min-w-17 items-center gap-1 text-[12px] text-muted tabular-nums',
            '@max-[680px]/mail:gap-0.5 @max-[440px]/mail:text-[10px]',
          )}
        >
          <span className="mr-2 truncate @max-[680px]/mail:mr-1" role="status">
            {busy ? 'Updating…' : position}
          </span>
          <IconButton
            label="Previous conversation"
            shortcut={keys('previous')}
            onClick={onPrevious}
            disabled={!onPrevious}
          >
            <ChevronUp size={16} />
          </IconButton>
          <IconButton
            label="Next conversation"
            shortcut={keys('next')}
            onClick={onNext}
            disabled={!onNext}
          >
            <ChevronDown size={16} />
          </IconButton>
        </div>
      </div>
      <div
        className="reader-scroll flex-1 overflow-auto focus-visible:outline-none"
        ref={scroller}
        tabIndex={-1}
      >
        <div className="reader-content mx-auto w-full max-w-210 px-10 pt-8 pb-10 @max-[680px]/mail:px-6.5 @max-[680px]/mail:py-6 @max-[440px]/mail:px-5">
          <div className="reader-eyebrow flex items-center gap-2 text-[12px] text-muted">
            <AccountMark account={account} size={16} />
            <span className="max-w-1/2 truncate font-medium text-secondary" title={account.email}>
              {account.name}
            </span>
            <ChevronRight size={12} className="shrink-0 text-faint" />
            <span className="truncate">
              {history.length > 1
                ? history.length +
                  ' messages · ' +
                  participants.slice(0, 3).join(', ') +
                  (participants.length > 3 ? ' +' + (participants.length - 3) : '')
                : 'Conversation'}
            </span>
          </div>
          <h1 className="mt-3 mb-5.5 text-[26px] leading-[1.3] font-semibold tracking-[-0.025em] text-strong [overflow-wrap:anywhere] @max-[680px]/mail:text-[23px]">
            {newest.subject || '(No subject)'}
          </h1>
          <div className="conversation-messages">
            {[...history, ...drafts].map((message) => {
              if (foldedIds.has(message.id))
                return message.id === folded[0].id ? (
                  <button
                    key="folded"
                    className={cn(
                      'folded-messages mb-4 flex w-full items-center text-[12px] text-secondary hover:text-strong',
                      'before:h-px before:flex-1 before:bg-border-strong after:h-px after:flex-1 after:bg-border-strong',
                      '[&+.message-card]:border-t-0 [&+.message-card]:pt-0 [&:hover_span]:bg-hover',
                    )}
                    onClick={() => setShowAll(true)}
                  >
                    <span className="inline-flex items-center gap-1.5 rounded-full border border-border-strong px-3 py-1 transition-colors">
                      {folded.length} earlier messages <ChevronDown size={13} />
                    </span>
                  </button>
                ) : null
              const open = expanded.has(message.id) || messages.length === 1
              const draft = isDraft(message)
              const sender = message.from[0]
              const when = messageDate(message.receivedAt)
              const recipients = [...message.to, ...message.cc].map((a) => a.name || a.email)
              const attachments = message.attachments?.filter(showAttachment) || []
              return (
                <article
                  className={cn(
                    'message-card border-t border-border-strong py-5',
                    !open && 'collapsed-message py-3.5',
                    draft &&
                      'draft-message -mx-5 mt-1.5 rounded-xl border border-dashed border-foreground/22 px-5 [&+.draft-message]:mt-2.5',
                  )}
                  aria-label={draft ? 'Draft, not sent' : undefined}
                  key={message.id}
                >
                  <div className="message-heading flex items-center gap-3 @max-[680px]/mail:gap-2.25">
                    {draft ? (
                      <span
                        className="draft-mark grid place-items-center w-8.75 h-8.75 shrink-0 border border-dashed border-foreground/28 rounded-full text-muted"
                        aria-hidden="true"
                      >
                        <PencilEdit size={16} />
                      </span>
                    ) : (
                      <SenderAvatar
                        name={sender?.name || sender?.email || '?'}
                        email={sender?.email}
                        color={account.color}
                        size={35}
                        remoteImages={settings.remoteImages}
                      />
                    )}
                    <button
                      className="message-person flex min-w-0 flex-1 flex-col items-start gap-0.5 text-left disabled:opacity-100 [&:enabled:hover_.message-to]:text-foreground"
                      onClick={() => toggle(message.id, setExpanded)}
                      aria-expanded={open}
                      title={
                        messages.length === 1
                          ? undefined
                          : open
                            ? 'Collapse message'
                            : 'Expand message'
                      }
                      disabled={messages.length === 1}
                    >
                      {draft ? (
                        <span className="sender-name flex max-w-full flex-wrap items-center gap-2 text-[13px] font-medium text-secondary">
                          <span className="draft-badge py-0 px-1.5 rounded-xs bg-draft/14 text-draft text-[11px] font-[550] leading-[18px]">
                            Draft
                          </span>
                          Not sent yet
                        </span>
                      ) : (
                        <span
                          className={cn(
                            'sender-name flex max-w-full items-baseline gap-x-2',
                            open ? 'flex-wrap text-strong' : 'text-secondary',
                          )}
                        >
                          <span
                            className="truncate text-[13px] font-semibold"
                            title={sender && formatAddress(sender)}
                          >
                            {sender?.name || sender?.email}
                          </span>
                          {sender?.name && (
                            <span
                              className="sender-address truncate text-[12px] text-muted"
                              title={sender.email}
                            >
                              {sender.email}
                            </span>
                          )}
                        </span>
                      )}
                      <span className="message-to max-w-full truncate text-[12px] text-muted transition-colors">
                        {!open
                          ? message.preview
                          : recipients.length
                            ? 'to ' + recipients.join(', ')
                            : draft
                              ? 'No recipients yet'
                              : 'to undisclosed recipients'}
                      </span>
                    </button>
                    {attachments.length > 0 && !open && (
                      <Paperclip
                        size={13}
                        className="message-attachment-hint text-muted shrink-0"
                      />
                    )}
                    {message.security?.encrypted && (
                      <Lock
                        size={12}
                        className="message-encrypted text-muted shrink-0"
                        aria-label="Encrypted"
                      />
                    )}
                    <time
                      className="shrink-0 text-[12px] whitespace-nowrap text-muted tabular-nums"
                      dateTime={message.receivedAt}
                      title={longDate(message.receivedAt)}
                    >
                      {draft && 'Saved '}
                      <span className="@max-[680px]/mail:hidden">
                        {when.date}
                        {when.time && ' · ' + when.time}
                      </span>
                      <span className="hidden @max-[680px]/mail:inline">
                        {shortDate(message.receivedAt)}
                      </span>
                    </time>
                    {/* Shown while the email is dark, and kept after switching it by hand, so the
                        way back never disappears. Untouched white emails look as they always did. */}
                    {open &&
                      canSwitch(message) &&
                      (colorsOf(message) === 'dark' || overrides.has(colorKey(message))) && (
                        <IconButton
                          label={
                            colorsOf(message) === 'dark'
                              ? 'Show with light background'
                              : 'Show in dark colors'
                          }
                          shortcut={keys('messageColors')}
                          onClick={() =>
                            switchTo([message], colorsOf(message) === 'dark' ? 'light' : 'dark')
                          }
                        >
                          {colorsOf(message) === 'dark' ? <Sun size={14} /> : <Moon size={14} />}
                        </IconButton>
                      )}
                    {!draft && (
                      <IconButton
                        label="Message details"
                        className="aria-expanded:bg-hover aria-expanded:text-strong"
                        aria-expanded={details.has(message.id)}
                        onClick={() => toggle(message.id, setDetails)}
                      >
                        <ChevronDown
                          size={15}
                          className={cn(
                            'details-chevron transition-[transform] duration-140 ease-[ease] [&.open]:transform-[rotate(180deg)]',
                            details.has(message.id) && 'open',
                          )}
                        />
                      </IconButton>
                    )}
                  </div>
                  {details.has(message.id) && (
                    <dl
                      className={cn(
                        'message-details mt-4 ml-11.75 grid grid-cols-[max-content_minmax(0,_1fr)] gap-x-4 gap-y-1.5',
                        'rounded-lg border border-border-strong bg-surface px-4 py-3.5 text-[12px] @max-[680px]/mail:ml-0',
                        '[&_dt]:text-muted [&_dd]:select-text [&_dd]:[overflow-wrap:anywhere]',
                      )}
                    >
                      <dt>From</dt>
                      <dd>{message.from.map(formatAddress).join(', ')}</dd>
                      {message.replyTo.length > 0 && (
                        <>
                          <dt>Reply to</dt>
                          <dd>{message.replyTo.map(formatAddress).join(', ')}</dd>
                        </>
                      )}
                      <dt>To</dt>
                      <dd>{message.to.map(formatAddress).join(', ') || '—'}</dd>
                      {message.cc.length > 0 && (
                        <>
                          <dt>Cc</dt>
                          <dd>{message.cc.map(formatAddress).join(', ')}</dd>
                        </>
                      )}
                      <dt>Date</dt>
                      <dd>{longDate(message.receivedAt)}</dd>
                      <dt>Account</dt>
                      <dd>
                        {account.name} · {account.email}
                      </dd>
                      <dt>Message ID</dt>
                      <dd>{message.messageId?.join(', ') || message.id}</dd>
                    </dl>
                  )}
                  {open && (
                    <div className="message-content pt-5 pl-11.75 @max-[680px]/mail:pl-0">
                      {!loading && !(message.security && withheld(message.security)) && (
                        <AuthAction key={message.id} message={message} />
                      )}
                      <EmailBody
                        message={message}
                        remoteImages={settings.remoteImages}
                        loading={loading && !message.html && !message.text}
                        darkColors={colorsOf(message) === 'dark'}
                        onColorSwitchable={(value) => markSwitchable(colorKey(message), value)}
                        onLinkHover={setLink}
                        onMailto={onMailto}
                        onUnlock={onUnlock}
                        onOpenEncryption={onOpenEncryption}
                        onFindKey={onFindKey}
                      />
                      {attachments.length > 0 && (
                        <div className="attachment-list flex gap-2.5 flex-wrap mt-5">
                          {attachments.map((attachment) => {
                            const Icon = attachmentIcon(attachment.type, attachment.name)
                            return (
                              <div
                                className={cn(
                                  'attachment-card flex max-w-full items-center gap-1 rounded-lg border border-border-strong bg-surface pr-1.5',
                                  'transition-colors hover:border-foreground/25 focus-within:border-foreground/25',
                                )}
                                key={attachment.blobId}
                              >
                                <button
                                  className="attachment-open flex min-w-0 max-w-70 items-center gap-2.5 rounded-[7px] py-2 pr-2.5 pl-2 text-left transition-colors hover:bg-hover focus-visible:-outline-offset-2"
                                  title={'Open ' + attachment.name}
                                  onClick={() =>
                                    void api
                                      .attachment(account.id, attachment, true)
                                      .catch((e) => notify(friendlyError(e), 'error'))
                                  }
                                >
                                  <span className="attachment-icon grid place-items-center w-8.5 h-8.5 shrink-0 p-0 rounded-[7px] text-primary bg-primary-tint">
                                    <Icon size={18} strokeWidth={1.6} />
                                  </span>
                                  <span className="attachment-label min-w-0">
                                    <strong className="block truncate text-[12px] font-[550] text-strong">
                                      {attachment.name}
                                    </strong>
                                    <span className="mt-0.5 block text-[11px] text-muted">
                                      {extension(attachment.name)} · {formatBytes(attachment.size)}
                                    </span>
                                  </span>
                                </button>
                                <IconButton
                                  label={'Save ' + attachment.name}
                                  className="shrink-0"
                                  onClick={() =>
                                    void api
                                      .attachment(account.id, attachment, false)
                                      .catch((e) => notify(friendlyError(e), 'error'))
                                  }
                                >
                                  <Download size={16} />
                                </IconButton>
                              </div>
                            )
                          })}
                        </div>
                      )}
                      {draft && (
                        <div className="draft-message-actions mt-4 flex flex-wrap gap-1.5">
                          <Button onClick={() => onEditDraft(message)}>
                            <PencilEdit size={14} />
                            Continue editing
                          </Button>
                          <Button variant="ghost" onClick={() => onDiscardDraft(message)}>
                            <Trash2 size={14} />
                            Discard draft
                          </Button>
                        </div>
                      )}
                    </div>
                  )}
                </article>
              )
            })}
          </div>
          {last && (
            <div
              className={cn(
                'reply-panel mt-2 ml-11.75 flex flex-wrap items-center gap-1 rounded-xl border border-border-strong bg-surface p-1.5',
                '[&_.button]:min-h-9 [&_.button]:focus-visible:outline-offset-0 [&_.shortcut-keys]:flex-wrap @max-[680px]/mail:ml-0',
              )}
            >
              <Button
                variant="ghost"
                className="reply-prompt min-w-0 flex-[1_1_180px] justify-start gap-2.5 text-left text-[13px] text-strong"
                onClick={() => onReply(last, 'reply')}
              >
                <Reply size={17} className="text-primary" />
                <span className="truncate">
                  Reply to {last.from[0]?.name || last.from[0]?.email || 'sender'}
                </span>
                <ShortcutHint id="reply" className="max-w-1/2" />
              </Button>
              <div className="reply-bar flex max-w-full flex-wrap gap-1 [&_.button]:max-w-full">
                <Button variant="ghost" onClick={() => onReply(last, 'replyAll')}>
                  <ReplyAll size={16} />
                  Reply all
                  <ShortcutHint id="replyAll" />
                </Button>
                <Button variant="ghost" onClick={() => onReply(last, 'forward')}>
                  <Forward size={16} />
                  Forward
                  <ShortcutHint id="forward" />
                </Button>
              </div>
            </div>
          )}
        </div>
      </div>
      {link && (
        <div
          className={cn(
            'link-status shadow-[0_4px_14px_#0003] absolute left-3 bottom-3 max-w-[min(640px,_calc(100%_-_24px))] py-1.25',
            'px-2.25 overflow-hidden text-ellipsis whitespace-nowrap text-[11px] text-secondary bg-raised border',
            'border-solid border-border-strong rounded-md pointer-events-none z-5',
          )}
          aria-hidden="true"
        >
          {link}
        </div>
      )}
    </div>
  )
}
