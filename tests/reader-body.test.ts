import { createElement } from '../apps/desktop/node_modules/react'
import { renderToStaticMarkup } from '../apps/desktop/node_modules/react-dom/server'
import { describe, expect, it, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import type { Message } from '../packages/core/src'
import {
  emailBodyHtml,
  inlineContentId,
  showAttachment,
} from '../apps/desktop/src/renderer/src/email-html'
import { day, longDate, messageDate, shortDate } from '../apps/desktop/src/renderer/src/mail-date'

describe('email body fallback', async () => {
  // Import the reader while collecting, so its large module graph is not
  // transformed inside a test's timeout on a busy machine.
  vi.stubGlobal('location', { search: '', protocol: 'file:' })
  vi.stubGlobal('window', {})
  const { EmailBody } = await import('../apps/desktop/src/renderer/src/Reader')
  vi.unstubAllGlobals()

  it('repairs cached messages with the plain-text body duplicated in the HTML field', () => {
    const text = readFileSync(new URL('./fixtures/plain-email.txt', import.meta.url), 'utf8')
    const html = emailBodyHtml({ text, html: text, preview: 'Hi, I’m Bartek…' })
    expect(html).toContain('white-space:pre-wrap')
    expect(html).toContain('Hi,\n\nI&#39;m Bartek')
    expect(html).toContain('     _,\n__( `)&lt;\n\\____)')
    expect(html).toContain('<a href="https://watchgoose.com/open-source/">')
  })
  it('keeps sender HTML formatting when an actual HTML body is present', () => {
    const html = '<p>Hello <strong>there</strong>.</p><p>Another paragraph.</p>'
    expect(emailBodyHtml({ html, text: 'Hello there.\n\nAnother paragraph.', preview: '' })).toBe(
      html,
    )
  })
  it.each([
    '<!DOCTYPE html>\n<html xmlns:v="urn:schemas-microsoft-com:vml" style="line-height:1.5"><head><meta charset="utf-8"><title>Weekly database report</title></head><body><table><tr><td>Database report</td></tr></table></body></html>',
    '<!DOCTYPE html>\n<html style="font-weight: 400"><head><meta charset="utf-8"></head><body><h1>Weekly Report</h1><p>Your activity this week.</p></body></html>',
    '<p>Hello <strong>there</strong>.</p><p>Another paragraph.</p>',
    '<img src="cid:logo@example.test" alt="Report">',
  ])('renders HTML duplicated in both body fields: %s', (html) => {
    expect(emailBodyHtml({ html, text: html, preview: 'Weekly report' })).toBe(html)
    expect(emailBodyHtml({ html: `\n${html}\n`, text: html, preview: '' })).toBe(`\n${html}\n`)
  })
  it('keeps literal markup in duplicated plain text escaped', () => {
    const text = 'Use <br> literally & keep "quotes".\nSender <sender@example.test>'
    const html = emailBodyHtml({ html: text, text, preview: '' })
    expect(html).toContain('white-space:pre-wrap')
    expect(html).toContain('Use &lt;br&gt; literally &amp; keep &quot;quotes&quot;.\n')
    expect(html).toContain('Sender &lt;sender@example.test&gt;')
  })
  it('keeps balanced URL delimiters and leaves surrounding punctuation outside the link', () => {
    const text = 'Read (https://example.test/Issue_(bug)). See also HTTPS://[::1]!'
    const html = emailBodyHtml({ text, preview: '' })
    expect(html).toContain(
      '(<a href="https://example.test/Issue_(bug)">https://example.test/Issue_(bug)</a>).',
    )
    expect(html).toContain('<a href="HTTPS://[::1]">HTTPS://[::1]</a>!')
  })
  it('escapes literal markup and link attributes in plain text', () => {
    const html = emailBodyHtml({
      text: 'Use <br> literally & keep "quotes".\nhttps://example.test/?a=1&b=2" title="unexpected',
      preview: '',
    })
    expect(html).toContain('Use &lt;br&gt; literally &amp; keep &quot;quotes&quot;.\n')
    expect(html).toContain(
      '<a href="https://example.test/?a=1&amp;b=2">https://example.test/?a=1&amp;b=2</a>',
    )
    expect(html).not.toContain(' title="unexpected')
    expect(html).not.toContain('<br>')
  })
  it('shows plain text outside the HTML frame until the frame has readable content', () => {
    const message = {
      id: 'message',
      accountId: 'account',
      from: [],
      text: 'The message body remains readable.',
    } as Message
    const markup = renderToStaticMarkup(createElement(EmailBody, { message, remoteImages: false }))
    expect(markup).toMatch(/class="[^"]*\bemail-fallback\b[^"]*"/)
    expect(markup).toContain('The message body remains readable.')
  })
  it('keeps duplicated HTML source out of the plain-text fallback', () => {
    const html = '<p>Your <strong>monthly</strong> report.</p>'
    const message = { text: html, html, preview: 'Your monthly report.' } as Message
    const markup = renderToStaticMarkup(createElement(EmailBody, { message, remoteImages: false }))
    expect(markup).toContain('Your monthly report.')
    expect(markup).not.toContain('&lt;strong&gt;')
  })
})

describe('reader attachments', () => {
  it('resolves escaped inline image IDs while preserving their case and literal percent signs', () => {
    expect(inlineContentId('CID:Logo%2D1%40example.test')).toBe('Logo-1@example.test')
    expect(inlineContentId('cid:40%off@example.test')).toBe('40%off@example.test')
    expect(inlineContentId('https://images.example.test/cid:logo')).toBeUndefined()
  })

  it('keeps files with a Content-ID accessible unless they are inline images', () => {
    const file = { type: 'application/pdf', cid: 'report@example.test' }
    expect(showAttachment(file)).toBe(true)
    expect(showAttachment({ ...file, disposition: 'inline' })).toBe(true)
    expect(showAttachment({ type: 'image/png' })).toBe(true)
    const logo = { type: 'image/png', cid: 'logo@example.test' }
    expect(showAttachment(logo)).toBe(false)
    expect(showAttachment({ ...logo, disposition: 'inline' })).toBe(false)
    expect(showAttachment({ ...logo, disposition: 'Attachment' })).toBe(true)
  })
})

describe('mail dates', () => {
  it.each(['', 'not a date'])(
    'keeps list and reader usable for an invalid timestamp %j',
    (date) => {
      expect(shortDate(date)).toBe('—')
      expect(day(date)).toBe('Unknown date')
      expect(longDate(date)).toBe('Unknown date')
      expect(messageDate(date)).toEqual({ date: 'Unknown date', time: '' })
    },
  )
})
