import { describe, expect, it } from 'vitest'
import {
  highlightedRecipient,
  pastedAddresses,
  recipientSeparator,
} from '../apps/desktop/src/renderer/src/RecipientField'

describe('typing recipients', () => {
  const suggestions = [
    { name: 'Alex', email: 'alex@example.com' },
    { name: 'Alex', email: 'alex@example.co.uk' },
  ]

  it('lets Enter or Tab keep a complete address even when a suggestion starts with it', () => {
    expect(highlightedRecipient('alex@example.co', suggestions)).toBe(-1)
    expect(highlightedRecipient('alex@', suggestions)).toBe(0)
  })

  it('lets the user select a longer address and follows that address if suggestions change', () => {
    const selected = suggestions[1].email
    expect(highlightedRecipient('alex@example.co', suggestions, selected)).toBe(1)
    expect(highlightedRecipient('alex@example.co', [suggestions[1]], selected)).toBe(0)
    expect(highlightedRecipient('alex@example.co', [suggestions[0]], selected)).toBe(-1)
  })

  it('only treats punctuation outside a quoted name as the end of the address', () => {
    const value = '"Chen \\"May\\"" <maya@example.org>'
    const caret = (selectionStart: number) => ({ value, selectionStart })
    expect(recipientSeparator(',', caret(5))).toBe(false)
    expect(recipientSeparator(';', caret(value.indexOf('May')))).toBe(false)
    expect(recipientSeparator(',', caret(value.length))).toBe(true)
    expect(recipientSeparator(';', caret(value.length))).toBe(true)
  })
})

describe('pasting recipients', () => {
  it('replaces selected text instead of silently prefixing the first address', () => {
    const field = { value: 'alex', selectionStart: 0, selectionEnd: 4 }
    expect(pastedAddresses(field, 'maya@example.org; sam@example.org')).toEqual([
      { name: '', email: 'maya@example.org' },
      { name: '', email: 'sam@example.org' },
    ])
  })

  it('keeps text on either side of the caret when pasting multiple lines', () => {
    const field = { value: 'maya@example.org', selectionStart: 4, selectionEnd: 4 }
    expect(pastedAddresses(field, '@work.org\r\nsam')).toEqual([
      { name: '', email: 'maya@work.org' },
      { name: '', email: 'sam@example.org' },
    ])
  })
})
