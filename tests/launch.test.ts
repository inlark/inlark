import { EventEmitter } from 'node:events'
import { expect, it, vi } from 'vitest'

const app = Object.assign(new EventEmitter(), {
  requestSingleInstanceLock: () => true,
  whenReady: () => new Promise<never>(() => {}),
})
const create = vi.fn()
vi.mock('electron', () => ({
  app,
  BrowserWindow: create,
  protocol: { registerSchemesAsPrivileged: vi.fn() },
}))
vi.mock('../apps/desktop/src/main/app-identity', () => ({ configureAppIdentity: vi.fn() }))
vi.mock('../apps/desktop/src/main/storage', () => ({ preferSecretService: vi.fn() }))
vi.mock('../apps/desktop/src/main/crypto-open', () => ({}))
vi.mock('../apps/desktop/src/main/imap-index/open', () => ({}))
vi.mock('../apps/desktop/src/main/updates', () => ({ UpdateManager: class {} }))
vi.mock('../apps/desktop/src/main/service', () => ({}))

it('defers mail links and second launches until the main process can create its window', async () => {
  await import('../apps/desktop/src/main/index')
  const event = { preventDefault: vi.fn() }
  app.emit('open-url', event, 'mailto:hi@example.org')
  app.emit('second-instance', event, ['inlark', 'MAILTO:hi@example.org'])
  app.emit('second-instance', event, ['inlark'])
  expect(event.preventDefault).toHaveBeenCalledOnce()
  expect(create).not.toHaveBeenCalled()
})
