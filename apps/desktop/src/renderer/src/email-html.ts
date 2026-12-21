import type { Config } from 'dompurify'
import { plainTextHtml, type Attachment, type Message, type RemoteImageConsent } from '@inlark/core'

/** Only images can be displayed inline. A Content-ID on a document must not hide the file. */
export const showAttachment = (file: Pick<Attachment, 'type' | 'cid' | 'disposition'>) =>
  !file.cid || file.disposition?.toLowerCase() === 'attachment' || !/^image\//i.test(file.type)

/** A cid: URL may escape characters from the Content-ID header. */
export function inlineContentId(source: string): string | undefined {
  if (!/^cid:/i.test(source)) return
  const id = source.slice(4)
  try {
    return decodeURIComponent(id)
  } catch {
    // Some senders leave a literal percent sign in their IDs.
    return id
  }
}

/** Manual consent belongs to just the open message, even if another account reuses its ID. */
export function remoteImageAccess(
  message: Pick<Message, 'accountId' | 'id' | 'security'>,
  remoteImages: boolean,
  consent: string | null,
): { scope: string; mode: 'blocked' | 'automatic' | RemoteImageConsent } {
  const encrypted = !!message.security?.encrypted
  const scope = JSON.stringify([message.accountId, message.id, encrypted])
  if (consent === scope) return { scope, mode: encrypted ? 'encrypted' : 'once' }
  return { scope, mode: remoteImages && !encrypted ? 'automatic' : 'blocked' }
}

// Cached JMAP bodies can match for either MIME type. Look for a document, paired
// elements, or image markup; a literal <br> or <sender@example.test> is still text.
const htmlMarkup =
  /<(?:!doctype\s+html|html|head|body)(?:\s|>)|<([a-z][a-z\d:-]*)\b[^>]*>[\s\S]*?<\/\1\s*>|<(?:img|hr)\b[^>]*>/i

/** Keep raw HTML out of the reader fallback and quoted replies when both bodies are HTML. */
export function plainAlternative(message: Pick<Message, 'html' | 'text'>): string | undefined {
  const text = message.text?.trim()
  if (!text || (text === message.html?.trim() && htmlMarkup.test(text))) return
  return message.text
}

/** Repair duplicated plain-text bodies without escaping duplicated HTML bodies. */
export function emailBodyHtml(message: Pick<Message, 'html' | 'text' | 'preview'>): string {
  const text = plainAlternative(message)
  const html = message.html?.trim()
  if (html && html !== text?.trim()) return message.html!
  return plainTextHtml(text || message.preview || 'No readable message body is available.')
}

/** HTML from mail or a signature keeps its layout, but nothing that runs, submits or restyles the app. */
export const emailSanitizeOptions: Config = {
  FORBID_TAGS: [
    'script',
    'style',
    'iframe',
    'frame',
    'object',
    'embed',
    'form',
    'input',
    'button',
    'textarea',
    'select',
    'meta',
    'base',
    'link',
    'svg',
    'math',
    'video',
    'audio',
    'source',
  ],
  FORBID_ATTR: ['srcset', 'action', 'formaction', 'ping', 'autofocus', 'contenteditable'],
}
