import type { MailService } from './service'

/** Repeated quit requests must neither bypass the wait nor restart it after a timeout. */
export function createQuitHandler(hide: () => void, quit: () => void) {
  let state: 'idle' | 'waiting' | 'ready' = 'idle'
  const resume = () => {
    state = 'ready'
    quit()
  }
  return (event: { preventDefault(): void }, service?: MailService) => {
    if (state === 'waiting') {
      event.preventDefault()
      return
    }
    if (state === 'idle' && service?.hasPendingSends()) {
      state = 'waiting'
      event.preventDefault()
      hide()
      void service.flushSends().then(resume, resume)
      return
    }
    service?.dispose()
  }
}
