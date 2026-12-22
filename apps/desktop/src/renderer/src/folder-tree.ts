import type { Mailbox } from '@inlark/core'

export interface FolderNode {
  box: Mailbox
  /** Names of the folders around this one, outermost first. */
  parents: string[]
  children: FolderNode[]
}
export interface FolderRow extends FolderNode {
  /** How far to indent the row, starting at 0. */
  depth: number
}

/** Special folders come first, in the order the sidebar lists them. */
const roleOrder = ['inbox', 'sent', 'drafts', 'archive', 'junk', 'trash']
const roleRank = ({ role }: Mailbox) =>
  !role
    ? roleOrder.length + 1
    : roleOrder.includes(role)
      ? roleOrder.indexOf(role)
      : roleOrder.length
/** Alphabetical the way people read it: ignoring case, and with “Week 2” before “Week 10”. */
const names = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' })

/**
 * Arranges an account's folders the way they are nested on the server, alphabetically within each
 * folder. Special folders always stand at the top level, because that is where the app shows them.
 */
export function folderTree(boxes: readonly Mailbox[]): FolderNode[] {
  const nodes = new Map(
    boxes.map((box): [string, FolderNode] => [box.id, { box, parents: [], children: [] }]),
  )
  const parentOf = (box: Mailbox) => (box.parentId ? nodes.get(box.parentId) : undefined)
  // Some servers keep every folder inside the Inbox. It's only a prefix there, not a choice.
  const inboxIsPrefix = boxes.every((box) => box.role === 'inbox' || parentOf(box))
  const nestedIn = ({ box }: FolderNode) => {
    const parent = box.role ? undefined : parentOf(box)
    return inboxIsPrefix && parent?.box.role === 'inbox' ? undefined : parent
  }
  /** Servers can send folders that contain each other. They would never appear if nested. */
  const insideItself = (node: FolderNode) => {
    const seen = new Set<FolderNode>()
    let around = nestedIn(node)
    while (around && around !== node && !seen.has(around)) {
      seen.add(around)
      around = nestedIn(around)
    }
    return around === node
  }
  const roots: FolderNode[] = []
  for (const node of nodes.values()) {
    const parent = insideItself(node) ? undefined : nestedIn(node)
    ;(parent ? parent.children : roots).push(node)
  }
  const arrange = (siblings: FolderNode[], parents: string[]) => {
    siblings.sort(
      (a, b) => roleRank(a.box) - roleRank(b.box) || names.compare(a.box.name, b.box.name),
    )
    for (const node of siblings) {
      node.parents = parents
      arrange(node.children, [...parents, node.box.name])
    }
    return siblings
  }
  return arrange(roots, [])
}

/** The tree as a list of rows from top to bottom, leaving out what is inside closed folders. */
export function folderRows(
  nodes: readonly FolderNode[],
  isOpen: (node: FolderNode) => boolean = () => true,
  depth = 0,
): FolderRow[] {
  return nodes.flatMap((node) => [
    { ...node, depth },
    ...(isOpen(node) ? folderRows(node.children, isOpen, depth + 1) : []),
  ])
}

/** The full name of a folder, e.g. “Fruit / Apples”, for places that can't show the nesting. */
export const folderPath = ({ box, parents }: FolderNode) => [...parents, box.name].join(' / ')

/** Folders inside this one at any depth. */
export const foldersInside = (node: FolderNode): Mailbox[] =>
  folderRows(node.children).map((row) => row.box)
