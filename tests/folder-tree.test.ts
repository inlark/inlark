import { describe, expect, it } from 'vitest'
import type { Mailbox } from '@inlark/core'
import {
  folderPath,
  folderRows,
  foldersInside,
  folderTree,
} from '../apps/desktop/src/renderer/src/folder-tree'

const box = (id: string, parentId: string | null = null, role: string | null = null) =>
  ({ id, name: id, parentId, role }) as Mailbox
/** Each row as its name, indented by two spaces per level. */
const outline = (boxes: Mailbox[], closed: string[] = []) =>
  folderRows(folderTree(boxes), (node) => !closed.includes(node.box.id)).map(
    (row) => '  '.repeat(row.depth) + row.box.name,
  )

describe('folder tree', () => {
  it('nests folders in their parents, whatever order the server lists them in', () => {
    expect(
      outline([box('Oranges', 'Apples'), box('Apples', 'Fruit'), box('Fruit'), box('Bills')]),
    ).toEqual(['Bills', 'Fruit', '  Apples', '    Oranges'])
  })

  it('sorts each level alphabetically, ignoring case and counting numbers', () => {
    expect(
      outline([
        box('Work'),
        box('Week 10', 'Work'),
        box('week 2', 'Work'),
        box('bills'),
        box('Élan'),
        box('Family'),
      ]),
    ).toEqual(['bills', 'Élan', 'Family', 'Work', '  week 2', '  Week 10'])
  })

  it('lists special folders first and at the top level, with their own folders inside', () => {
    expect(
      outline([
        box('Bills'),
        box('[Gmail]'),
        box('Trash', '[Gmail]', 'trash'),
        box('Sent', '[Gmail]', 'sent'),
        box('Important', '[Gmail]'),
        box('2025', 'Archive'),
        box('Archive', null, 'archive'),
        box('Inbox', null, 'inbox'),
      ]),
    ).toEqual(['Inbox', 'Sent', 'Archive', '  2025', 'Trash', '[Gmail]', '  Important', 'Bills'])
  })

  it('treats the Inbox as a prefix only when the server keeps every folder inside it', () => {
    const inside = [
      box('Inbox', null, 'inbox'),
      box('Sent', 'Inbox', 'sent'),
      box('Fruit', 'Inbox'),
      box('Apples', 'Fruit'),
    ]
    expect(outline(inside)).toEqual(['Inbox', 'Sent', 'Fruit', '  Apples'])
    expect(outline([...inside, box('Bills')])).toEqual([
      'Inbox',
      '  Fruit',
      '    Apples',
      'Sent',
      'Bills',
    ])
  })

  it('keeps a folder whose parent is unknown', () => {
    expect(outline([box('Apples', 'gone'), box('Bills')])).toEqual(['Apples', 'Bills'])
  })

  it('keeps folders that contain themselves or each other, and what is inside them', () => {
    expect(
      outline([
        box('Loop', 'Loop'),
        box('Apples', 'Oranges'),
        box('Oranges', 'Apples'),
        box('Pears', 'Oranges'),
        box('Bills'),
      ]),
    ).toEqual(['Apples', 'Bills', 'Loop', 'Oranges', '  Pears'])
  })

  it('leaves out what is inside closed folders and still knows about it', () => {
    const boxes = [box('Fruit'), box('Apples', 'Fruit'), box('Oranges', 'Apples')]
    expect(outline(boxes, ['Fruit'])).toEqual(['Fruit'])
    expect(outline(boxes, ['Apples'])).toEqual(['Fruit', '  Apples'])
    expect(foldersInside(folderTree(boxes)[0]).map((b) => b.name)).toEqual(['Apples', 'Oranges'])
  })

  it('names a folder with the folders around it', () => {
    const rows = folderRows(
      folderTree([box('Fruit'), box('Apples', 'Fruit'), box('Oranges', 'Apples')]),
    )
    expect(rows.map(folderPath)).toEqual(['Fruit', 'Fruit / Apples', 'Fruit / Apples / Oranges'])
  })
})
