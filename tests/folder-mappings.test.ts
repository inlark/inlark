import { describe, expect, it, vi } from 'vitest'
import type { FolderMappingReview } from '@inlark/core'
import {
  folderReviewForSetup,
  initialFolderChoices,
} from '../apps/desktop/src/renderer/src/FolderMappings'

vi.mock('../apps/desktop/src/renderer/src/api', () => ({ api: {} }))
vi.mock('../apps/desktop/src/renderer/src/cache', () => ({ queryClient: {} }))

describe('folder review when signing in again', () => {
  const review: FolderMappingReview = {
    folders: ['INBOX', 'Sent', 'Drafts', 'Trash', 'New archive', 'Filed'].map((path) => ({
      path,
      name: path,
    })),
    mappings: {
      sent: { path: 'Sent', source: 'server' },
      drafts: { path: 'Drafts', source: 'server' },
      archive: { path: 'New archive', source: 'server' },
      trash: { path: 'Trash', source: 'server' },
      junk: null,
    },
  }

  it('reviews a missing saved path even if the server advertises a replacement', () => {
    const changed = folderReviewForSetup(review, {
      archive: { path: 'Old archive' },
      sent: { path: 'Filed' },
      junk: null,
    })
    expect(changed).toBeDefined()
    expect(initialFolderChoices(changed!)).toMatchObject({
      archive: { path: 'New archive' },
      sent: { path: 'Filed' },
      junk: null,
    })
    expect(review.mappings.sent?.path).toBe('Sent')
  })

  it('proposes creating a missing folder when the server has no replacement', () => {
    const changed = folderReviewForSetup(
      { ...review, mappings: { ...review.mappings, archive: undefined } },
      { archive: { path: 'Old archive' } },
    )
    expect(initialFolderChoices(changed!).archive).toEqual({ path: 'Archive', create: true })
  })

  it('keeps confirmed choices and explicit opt-outs without prompting again', () => {
    expect(folderReviewForSetup(review, { archive: { path: 'Filed' }, junk: null })).toBeUndefined()
    expect(folderReviewForSetup(review, { archive: null })).toBeUndefined()
    expect(folderReviewForSetup(review)).toBeUndefined()
  })
})
