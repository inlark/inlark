import { describe, expect, it } from 'vitest'
import {
  attachmentsOf,
  hasAttachment,
  previewText,
  textParts,
  toNewMessage,
} from '../packages/imap/src/convert'

describe('IMAP attachments', () => {
  const body = { part: '1', type: 'text/plain' }
  const embedded = { part: '2', type: 'text/html' }
  const original = {
    part: '2',
    type: 'message/rfc822',
    parameters: { name: 'original.eml' },
    size: 1250,
    childNodes: [embedded],
  }

  it.each(['attachment', undefined])(
    'keeps the original message as a file, out of the outer body (disposition: %s)',
    (disposition) => {
      const bodyStructure = {
        type: 'multipart/mixed',
        childNodes: [body, { ...original, disposition }],
      }
      const message = toNewMessage(
        { uid: 3, bodyStructure },
        { mailboxId: 'inbox', uidValidity: '1' },
      )
      expect(message.hasAttachment).toBe(true)
      expect(attachmentsOf({ ...message, id: 'm', threadId: 't' })).toMatchObject([
        { blobId: 'm/2', type: 'message/rfc822', name: 'original.eml', size: 1250 },
      ])
      expect(textParts(bodyStructure)).toEqual({ text: body })
    },
  )

  it('still reads text from a message explicitly forwarded inline', () => {
    expect(textParts({ ...original, disposition: 'inline' })).toEqual({ html: embedded })
  })

  it('only treats images with a Content-ID as embedded content', () => {
    const image = { type: 'image/png', id: '<logo@example.test>' }
    expect(hasAttachment(image)).toBe(false)
    expect(hasAttachment({ ...image, disposition: 'inline' })).toBe(false)
    expect(hasAttachment({ ...image, disposition: 'attachment' })).toBe(true)
    expect(
      hasAttachment({ type: 'application/pdf', id: '<file@example.test>', disposition: 'inline' }),
    ).toBe(true)
  })
})

describe('IMAP previews', () => {
  it('excludes armored encrypted content from previews and the metadata index', () => {
    expect(previewText('-----BEGIN PGP MESSAGE-----\r\n\r\nEncrypted packet bytes')).toBe('')
    expect(previewText('<p>&#45;----BEGIN PGP MESSAGE-----</p>Encrypted packet bytes', true)).toBe(
      '',
    )
  })
  it('normalizes whitespace and leaves quoted reply lines out', () => {
    expect(previewText(' Hello\tthere\r\n  > Old reply\n\nNew text ')).toBe('Hello there New text')
    expect(previewText('x'.repeat(300))).toHaveLength(256)
  })

  it('removes HTML tags and hidden blocks and decodes supported entities', () => {
    expect(
      previewText(
        '<HEAD><title>Hidden</title><style>CSS</style></HEAD>' +
          '<p>Hello&nbsp;<b>there</b> &amp; &lt;world&gt; &#39; &apos; &quot;</p>' +
          '<script type="text/javascript">hidden()</script><style>more CSS</style><p>Bye</p>',
        true,
      ),
    ).toBe("Hello there & <world> ' ' \" Bye")
  })

  it('reads numeric characters and decodes HTML only once', () => {
    expect(previewText('It&#8217;s&#160;ready &#x1F331; &amp;lt; &#38;gt;', true)).toBe(
      'It’s ready 🌱 &lt; &gt;',
    )
    expect(previewText('too large &#99999999; or invalid &#xD800;', true)).toBe(
      'too large &#99999999; or invalid &#xD800;',
    )
  })

  it('keeps content after whitespace in a closing head tag', () => {
    expect(previewText('<head>Hidden</head >Visible', true)).toBe('Visible')
  })

  it.each(['style', 'script', 'head'])('omits an unterminated %s block', (tag) => {
    expect(previewText(`<p>Visible</p><${tag}>Hidden<${tag}>Still hidden`, true)).toBe('Visible')
  })

  it('keeps visible text between separate hidden blocks', () => {
    expect(previewText('Before<style>CSS</style>Between<script>JS</script>After', true)).toBe(
      'Before Between After',
    )
  })

  it('preserves Unicode around mixed-case hidden tags', () => {
    expect(previewText('İstanbul<StYlE>CSS</sTyLe>世界', true)).toBe('İstanbul 世界')
  })

  it('requires an actual hidden tag name', () => {
    expect(previewText('<header>Heading</header><stylesheet>Text</stylesheet>', true)).toBe(
      'Heading Text',
    )
  })

  it.each([false, true])('bounds the input before processing (HTML: %s)', (html) => {
    expect(previewText(' '.repeat(4096) + 'Outside the preview sample', html)).toBe('')
    expect(previewText(' '.repeat(4095) + 'AB', html)).toBe('A')
  })

  it('omits a hidden block whose closing tag falls outside the sample', () => {
    expect(previewText('Before<style>' + ' '.repeat(4096) + '</style>After', true)).toBe('Before')
  })

  it('strips complete tags after malformed angle brackets', () => {
    expect(previewText('Hello <<b>world</b>', true)).toBe('Hello < world')
  })
})
