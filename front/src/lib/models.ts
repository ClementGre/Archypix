// Grouping models (feature 40): scorer defaults, the concept tree as the board shows it, and root input.

import type {ModelGroup} from '@/lib/types'
import {TagPath} from '@/lib/utils'

/** Zero-shot cut (`concepts::CONCEPT_DEFAULT_THRESHOLD`), also the `concept_score` default. */
export const CONCEPT_DEFAULT_THRESHOLD = 0.01
/** A learned probe's cut (`PROBE_DEFAULT_THRESHOLD`) — a balanced-class probability (§19 phase 4). */
export const PROBE_DEFAULT_THRESHOLD = 0.5

/** The threshold a concept's active scorer applies. */
export function effectiveThreshold(g: ModelGroup): number {
    return g.data.threshold ?? (g.data.learned ? PROBE_DEFAULT_THRESHOLD : CONCEPT_DEFAULT_THRESHOLD)
}

/** An override set while zero-shot scored is far too low once a probe takes over. */
export function staleThreshold(g: ModelGroup): boolean {
    return !!g.data.learned && g.data.threshold != null && g.data.threshold < PROBE_DEFAULT_THRESHOLD / 5
}

/** Display-form root text → wire path (the root field shows and edits display form). */
export const rootToWire = (display: string) => TagPath.toWire(TagPath.sanitize(display).clean)

export const groupName = (g: ModelGroup) => g.display_name?.trim() || g.slug

export interface GroupTreeNode {
    group: ModelGroup
    children: GroupTreeNode[]
}

/** Groups arrive parents first; children keep the served order. */
export function buildGroupTree(groups: ModelGroup[]): GroupTreeNode[] {
    const byId = new Map<string, GroupTreeNode>()
    const roots: GroupTreeNode[] = []
    for (const group of groups) {
        const node = {group, children: []}
        byId.set(group.id, node)
        const parent = group.parent_id ? byId.get(group.parent_id) : undefined
        if (parent) parent.children.push(node)
        else roots.push(node)
    }
    return roots
}

/** A group and every descendant's id, from the flat list. */
export function descendantIds(groups: ModelGroup[], id: string): Set<string> {
    const out = new Set([id])
    for (const g of groups) if (g.parent_id && out.has(g.parent_id)) out.add(g.id)
    return out
}

/** A group and every descendant's id — a merge target may not sit inside the merged subtree. */
export function subtreeIds(node: GroupTreeNode): Set<string> {
    const out = new Set<string>()
    const walk = (n: GroupTreeNode) => {
        out.add(n.group.id)
        n.children.forEach(walk)
    }
    walk(node)
    return out
}
