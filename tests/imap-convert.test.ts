import { describe, expect, it } from 'vitest'
import { attachmentsOf, hasAttachment, previewText } from '../packages/imap/src/convert'

it('keeps an attached document signature and its IMAP section, excluding only the envelope signature', () => {
  const type = 'application/x-pkcs7-signature'
  const text = { part: '1.1', type: 'text/plain' }
  const signature = { part: '2', type, parameters: { name: 'smime.p7s' } }
  const bodyStructure = {
    type: 'multipart/signed',
    childNodes: [
      {
        type: 'multipart/mixed',
        childNodes: [
          text,
          { part: '1.2', type: 'application/pdf', parameters: { name: 'report.pdf' } },
          { part: '1.3', type, parameters: { name: 'report.p7s' } },
        ],
      },
      signature,
    ],
  }
  expect(attachmentsOf({ id: 'm', bodyStructure })).toMatchObject([
    { blobId: 'm/1.2', name: 'report.pdf' },
    { blobId: 'm/1.3', name: 'report.p7s' },
  ])
  expect(hasAttachment({ ...bodyStructure, childNodes: [text, signature] })).toBe(false)
})

describe('IMAP previews', () => {
  it('excludes armored encrypted content from previews and the metadata index', () => {
    expect(previewText('-----BEGIN PGP MESSAGE-----\r\n\r\nEncrypted packet bytes')).toBe('')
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
