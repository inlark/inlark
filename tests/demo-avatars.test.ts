import { afterEach, describe, expect, it, vi } from 'vitest'
import { demoAccounts, demoAPI } from '../apps/desktop/src/renderer/src/demo'

afterEach(() => vi.unstubAllGlobals())

it('keeps the sample reply in Maya’s conversation and addressed to her', async () => {
  const [draft] = await demoAPI.drafts()
  const [original, reply] = await demoAPI.conversation(draft.accountId, draft.replyThreadId!)
  expect(draft.to[0].name).toBe('Maya Chen')
  expect(draft.to).toEqual(original.from)
  expect(reply.id).toBe(draft.serverId)
  expect(draft.encryptionRequired).toBe(original.security?.encrypted)
})

describe('demo sender pictures', () => {
  it('uses the initials fallback for Medium instead of an invisible icon', async () => {
    expect(await demoAPI.senderAvatar('digest@medium.com')).toBeNull()
  })

  it('uses real sender domains throughout the sample catalog', async () => {
    for (let index = 0; index < 21; index++) {
      const [message] = await demoAPI.conversation(demoAccounts[0].id, `thread-${index}`)
      const domain = message.from[0].email.split('@')[1]
      expect(domain).toMatch(/\.[a-z]{2,}$/)
      expect(domain.endsWith('.example')).toBe(false)
    }
  })

  it('loads pictures from the local resolver in the browser demo', async () => {
    const image = 'data:image/png;base64,aWNvbg=='
    const fetch = vi.fn(async () => new Response(JSON.stringify({ image })))
    vi.stubGlobal('window', {})
    vi.stubGlobal('fetch', fetch)

    expect(await demoAPI.senderAvatar('updates@tm.openai.com')).toBe(image)
    expect(fetch).toHaveBeenCalledWith('/__demo/avatar?email=updates%40tm.openai.com', {
      credentials: 'omit',
    })
  })

  it('uses the desktop resolver in the native demo', async () => {
    const senderAvatar = vi.fn(async () => 'data:image/png;base64,aWNvbg==')
    vi.stubGlobal('window', { mail: { senderAvatar } })

    expect(await demoAPI.senderAvatar('notifications@github.com')).toBe(
      'data:image/png;base64,aWNvbg==',
    )
    expect(senderAvatar).toHaveBeenCalledWith('notifications@github.com')
  })
})
