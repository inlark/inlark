import { describe, expect, it } from 'vitest'
import { mailtoDraft } from '../packages/core/src'

describe('email links', () => {
  it('keeps plus addresses and collects recipients from the path and repeated fields', () => {
    const draft = mailtoDraft(
      'MAILTO:ann+work@example.com?To=tom+work@example.com&to=rob@example.com' +
        '&Cc=maya%2B1@example.com&cc=ben+2@example.com&BCC=bob@example.com',
    )
    expect(draft.to?.map((address) => address.email)).toEqual([
      'ann+work@example.com',
      'tom+work@example.com',
      'rob@example.com',
    ])
    expect(draft.cc?.map((address) => address.email)).toEqual([
      'maya+1@example.com',
      'ben+2@example.com',
    ])
    expect(draft.bcc?.[0].email).toBe('bob@example.com')
  })

  it('decodes fields once, preserving literal plus signs and encoded separators', () => {
    expect(
      mailtoDraft('mailto:?to=hi@example.com&SUBJECT=C++%20%26%20C%23&Body=a%3Db%0D%0Ac%2520d'),
    ).toEqual({
      to: [{ name: '', email: 'hi@example.com' }],
      cc: [],
      bcc: [],
      subject: 'C++ & C#',
      text: 'a=b\r\nc%20d',
    })
  })
})
