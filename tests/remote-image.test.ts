import { describe, expect, it, vi } from 'vitest'
import { publicFetch } from '../apps/desktop/src/main/public-fetch'
import * as remote from '../apps/desktop/src/main/remote-image'
import { MailService } from '../apps/desktop/src/main/service'
import { JsonStore } from '../apps/desktop/src/main/storage'
import { remoteImageAccess } from '../apps/desktop/src/renderer/src/email-html'
import { ipcSchemas } from '../packages/core/src'

type FetchResource = typeof publicFetch
const png = Buffer.from('89504e470d0a1a0a', 'hex')

describe('remote message images', () => {
  it('scopes a manual load to one message, account and encryption state', () => {
    const message = { accountId: 'personal', id: 'm1' }
    const encrypted = {
      ...message,
      security: { encrypted: true, state: 'decrypted', signature: 'unknown', confirmed: false },
    } as const
    const ordinary = remoteImageAccess(message, false, null)
    expect(ordinary.mode).toBe('blocked')
    expect(remoteImageAccess(message, true, null).mode).toBe('automatic')
    expect(remoteImageAccess(message, false, ordinary.scope).mode).toBe('once')
    for (const other of [{ ...message, id: 'm2' }, { ...message, accountId: 'work' }, encrypted])
      expect(remoteImageAccess(other, false, ordinary.scope).mode).toBe('blocked')
    const protectedMail = remoteImageAccess(encrypted, true, null)
    expect(protectedMail.mode).toBe('blocked')
    expect(remoteImageAccess(encrypted, false, protectedMail.scope).mode).toBe('encrypted')
    expect(remoteImageAccess(message, false, protectedMail.scope).mode).toBe('blocked')
  })

  it('permits a single ordinary image load without a vault and keeps encrypted loads gated', async () => {
    const url = 'https://images.example/logo'
    const load = vi.spyOn(remote, 'remoteImageData').mockResolvedValue('image')
    const service = new MailService(new JsonStore('unused'), () => {})
    try {
      service.settings = { ...service.settings, remoteImages: false }
      expect(ipcSchemas.remoteImage.safeParse([url]).success).toBe(true)
      expect(ipcSchemas.remoteImage.safeParse([url, undefined]).success).toBe(true)
      expect(await service.remoteImage(url)).toBeNull()
      expect(await service.remoteImage(url, 'encrypted')).toBeNull()
      expect(load).not.toHaveBeenCalled()
      expect(ipcSchemas.remoteImage.safeParse([url, 'once']).success).toBe(true)
      expect(await service.remoteImage(url, 'once')).toBe('image')
      expect(await service.remoteImage(url)).toBeNull()
      expect(service.settings.remoteImages).toBe(false)
      expect(load).toHaveBeenCalledTimes(1)
      service.settings = { ...service.settings, remoteImages: true }
      expect(await service.remoteImage(url, 'encrypted')).toBeNull()
      expect(await service.remoteImage(url)).toBe('image')
      vi.spyOn(service.encryption.vault, 'unlocked', 'get').mockReturnValue(true)
      expect(ipcSchemas.remoteImage.safeParse([url, 'encrypted']).success).toBe(true)
      expect(await service.remoteImage(url, 'encrypted')).toBe('image')
    } finally {
      vi.restoreAllMocks()
    }
  })

  it('follows public image redirects and identifies raster bytes despite a generic MIME type', async () => {
    const fetch = vi
      .fn<FetchResource>()
      .mockResolvedValueOnce({
        status: 302,
        type: 'text/html',
        bytes: Buffer.alloc(0),
        location: '/images/logo',
      })
      .mockResolvedValueOnce({ status: 200, type: 'application/octet-stream', bytes: png })
    expect(await remote.remoteImageData('https://images.example/redirect', fetch)).toBe(
      `data:image/png;base64,${png.toString('base64')}`,
    )
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([
      'https://images.example/redirect',
      'https://images.example/images/logo',
    ])
  })

  it('returns no image for unavailable content or unsafe redirect URLs', async () => {
    const failed = vi.fn<FetchResource>().mockRejectedValue(new Error('Network failure'))
    expect(await remote.remoteImageData('https://images.example/missing', failed)).toBeNull()
    const html = vi
      .fn<FetchResource>()
      .mockResolvedValue({ status: 200, type: 'text/html', bytes: Buffer.from('<html>') })
    expect(await remote.remoteImageData('https://images.example/not-image', html)).toBeNull()
    const redirect = vi.fn<FetchResource>().mockResolvedValue({
      status: 302,
      type: 'text/html',
      bytes: Buffer.alloc(0),
      location: 'file:///etc/passwd',
    })
    expect(await remote.remoteImageData('https://images.example/redirect', redirect)).toBeNull()
    expect(redirect).toHaveBeenCalledTimes(1)
  })
})
