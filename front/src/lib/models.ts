// Grouping models (feature 40): scorer defaults, the concept tree and timeline sections as the board shows them, and root input.

import type {ConceptDefaults, GroupingModel, ModelGroup, ModelKind, PeopleSettings, TimelineKind} from '@/lib/types'
import {formatRange, TagPath} from '@/lib/utils'

/** A model-wide picture list (no group): `GET …/pictures?state=`. */
export type ModelList = 'unmatched' | 'face_unknown' | 'pool'

/** What the members grid shows: a group's members (or, people, its face-unknown pictures), a
 *  model-wide list, or (null) every member. */
export type BoardPick = { group: string; faceUnknown?: boolean } | ModelList | null

/** The model page's query string (with its `?`) that shows `pick`. */
export function pickSearch(pick: BoardPick): string {
    const params = new URLSearchParams()
    if (typeof pick === 'string') params.set('state', pick)
    else if (pick) {
        params.set('group', pick.group)
        if (pick.faceUnknown) params.set('state', 'face_unknown')
    }
    return `?${params}`
}

export const FACES_OUT_OF_SCOPE = 'Outside what face recognition applies to'

export const MODEL_KIND_LABEL: Record<ModelKind, string> = {concepts: 'Concepts', timeline: 'Timeline', people: 'People'}

/** The board's wording per kind; its lists in display order. */
export const KIND_COPY: Record<ModelKind, {
    groups: string
    group: string
    empty: string
    lists: [ModelList, string, string][]
    merge: string
    remove: string
}> = {
    concepts: {
        groups: 'Concepts',
        group: 'concept',
        empty: "No concepts yet. Create one, or tag a picture under the main view's root.",
        lists: [['unmatched', 'Pictures in no concept', 'Every processed picture in scope is in a concept.']],
        merge: 'Its examples, rejections and prompts move to the target; its sub-concepts follow it.',
        remove: 'The concept, its sub-concepts, its rejections and your manual tags under its path are deleted, so it does not come back from those tags. To stop it tagging, hide it instead.',
    },
    people: {
        groups: 'People',
        group: 'person',
        empty: "No people yet. Name a face in the viewer (F), or tag a picture under the main view's root.",
        lists: [
            ['face_unknown', 'Tagged, face unknown', 'Every tagged person sits on a face.'],
            ['pool', 'Faces nobody is on', 'Every face is placed or flagged.'],
            ['unmatched', 'Pictures with no one', 'Every processed picture in scope shows someone.'],
        ],
        merge: 'Their faces, pins and rejections move to the target, which keeps its name.',
        remove: 'The person, their pins and rejections, and your manual tags under their path are deleted; their faces return to the pool. To stop them tagging, hide them instead.',
    },
    timeline: {
        groups: 'Timeline',
        group: 'group',
        empty: "No zones or events yet. They appear once dated pictures are in scope, or tag pictures under the main view's root.",
        lists: [['unmatched', 'Pictures in no group', 'Every dated picture in scope is in a zone or an event.']],
        merge: 'Its pictures join the target, which keeps its name.',
        remove: 'The group, its events if a series, and your manual tags under it are deleted. It may be found again; to stop it tagging, hide it instead.',
    },
}

export const kindCopy = (kind: ModelKind) => KIND_COPY[kind]

/** The (i) explanations of the model page's settings fields (feature 40 §7). */
export const SETTING_HELP = {
    requires: 'Only pictures with all of these tags are learned from and tagged by this smart group.',
    excludes: 'Pictures with any of these tags are left out: never learned from, never tagged.',
    categories: "A level above people, e.g. Family / Friends. Each person has at most one, set in the person's editor.",
    default_category: 'The category of people you did not put in one.',
    after_removal: 'When you take a person off a face, hold keeps the face unassigned; otherwise it is offered to the next most likely person.',
    zone_radius_m: 'Geotagged pictures this close to each other form a candidate place.',
    zone_min_days: 'A place becomes a zone (home, work, family) once its pictures span at least this many distinct days…',
    zone_min_months: '…spread over at least this many months, so a few long stays do not make a zone.',
    max_gap_hours: 'Outside zones, pictures further apart in time than this start a new event.',
    min_pictures: 'Fewer pictures than this do not make an event.',
    series_radius_m: 'Events whose main places lie this close form a series, e.g. repeated trips to the same town.',
    events_in_zones: 'Also cuts the pictures taken inside zones into events. Off, zones keep them all.',
    names: '{place} is the main city, widening to the region or country when the pictures spread further. Renamed groups keep their names.',
    series_removal: 'What removing a series tag from one picture means for the smart group.',
    place_corrections: 'Places you marked from the board as a zone, not a zone, or out of series. Remove one to undo it.',
    prompts: 'Texts describing the concept, in any language; a picture takes its best prompt score. From 3 tagged examples, a classifier learned from them replaces the prompts.',
    threshold: 'Pictures scoring at least this join the concept. Prompt scores are rescaled so 50% is a strict match; a learned score is a plain probability.',
    exclusive: 'Its sub-concepts compete: a picture goes to the best one above its threshold only. A manual tag always wins.',
} as const

export type SettingHelpKey = keyof typeof SETTING_HELP

export const TIMELINE_KIND_LABEL: Record<TimelineKind, string> = {zone: 'Zone', event: 'Event', series: 'Series'}

/** Board sections of a timeline: zones, then trips (series with their events, lone events), newest first. */
export function timelineSections(tree: GroupTreeNode[]): [string, GroupTreeNode[]][] {
    const newest = (a: GroupTreeNode, b: GroupTreeNode) =>
        (b.group.data.ends_at ?? '').localeCompare(a.group.data.ends_at ?? '')
    const sort = (nodes: GroupTreeNode[]): GroupTreeNode[] =>
        [...nodes].sort(newest).map((n) => ({...n, children: sort(n.children)}))
    const zones = tree.filter((n) => n.group.data.kind === 'zone').sort((a, b) => b.group.member_count - a.group.member_count)
    return ([['Zones', zones], ['Trips and events', sort(tree.filter((n) => n.group.data.kind !== 'zone'))]] as [string, GroupTreeNode[]][])
        .filter(([, nodes]) => nodes.length > 0)
}

/** `Lyon · Jun 3 – 9, 2024`, or a zone's day count. */
export function timelineSummary(g: ModelGroup): string {
    const d = g.data
    const when = d.kind === 'zone'
        ? `${d.days ?? 0} day${d.days === 1 ? '' : 's'}`
        : formatRange(d.starts_at ?? null, d.ends_at ?? null)
    return [d.place?.label ?? 'No place', when].filter(Boolean).join(' · ')
}

/** The group at a corrected point (the correction copied its place), else the nearest within 2 km. */
export function groupAt(groups: ModelGroup[], [lat, lng]: [number, number]): ModelGroup | null {
    const exact = groups.find((g) => g.data.place?.lat === lat && g.data.place.lng === lng)
    if (exact) return exact
    let best: ModelGroup | null = null
    let bestD = 2000
    for (const g of groups) {
        const p = g.data.place
        if (!p) continue
        // Equirectangular: exact enough at this range.
        const x = (p.lng - lng) * Math.cos(((p.lat + lat) / 2) * Math.PI / 180)
        const d = Math.hypot(x, p.lat - lat) * 111_195
        if (d <= bestD) [best, bestD] = [g, d]
    }
    return best
}

/** The people model's categories, the default one last (§7.1). */
export function peopleCategories(model: GroupingModel | null | undefined): { all: string[]; fallback: string } {
    const s = (model?.settings ?? {}) as PeopleSettings
    const fallback = s.default_category || 'Others'
    const named = (s.categories ?? []).filter((c) => c !== fallback)
    return {all: [...named, fallback], fallback}
}

/** A person's category: the stored one while the model still has it, else the default. */
export function categoryOf(model: GroupingModel | null | undefined, group: ModelGroup): string {
    const {all, fallback} = peopleCategories(model)
    const c = group.data.category
    return c && all.includes(c) ? c : fallback
}

/** Zero-shot cut (`concepts::CONCEPT_DEFAULT_THRESHOLD`), also the `concept_score` default. */
export const CONCEPT_DEFAULT_THRESHOLD = 0.003
/** A learned probe's cut (`PROBE_DEFAULT_THRESHOLD`) — a balanced-class probability (§19 phase 4). */
export const PROBE_DEFAULT_THRESHOLD = 0.5
/** A new `similar_to` leaf's cut: the backend has no default (§19 phase 9); uncalibrated, kept strict. */
export const SIMILAR_DEFAULT_MIN = 0.8
/** The model-set defaults, until `GET /grouping-models` serves the instance's. */
export const BUILT_IN_DEFAULTS: ConceptDefaults = {concept: CONCEPT_DEFAULT_THRESHOLD, probe: PROBE_DEFAULT_THRESHOLD}

/** The default cut of a concept's active scorer. */
export const defaultThreshold = (g: ModelGroup, d: ConceptDefaults) => (g.data.learned ? d.probe : d.concept)

/** The threshold a concept's active scorer applies. */
export function effectiveThreshold(g: ModelGroup, d: ConceptDefaults): number {
    return g.data.threshold ?? defaultThreshold(g, d)
}

/** An override set while zero-shot scored is far too low once a probe takes over. */
export function staleThreshold(g: ModelGroup, d: ConceptDefaults): boolean {
    return !!g.data.learned && g.data.threshold != null && g.data.threshold < d.probe / 5
}

/** How a score shows as a percentage: `zero_shot` (SigLIP sigmoids, tiny) through odds anchored at
 *  0.01 = 50 %; `linear` (probes, cosines) ×100. The stored value stays the raw one. */
export type ScoreScale = 'zero_shot' | 'linear'

// Odds of the 0.01 anchor: shown = sigmoid(logit(p) − logit(0.01)).
const ANCHOR_ODDS = 0.01 / 0.99

export function scoreToPercent(p: number, scale: ScoreScale): number {
    if (scale === 'linear') return p * 100
    return (100 * p) / (p + ANCHOR_ODDS * (1 - p))
}

export function percentToScore(pct: number, scale: ScoreScale): number {
    const s = pct / 100
    if (scale === 'linear') return s
    return (s * ANCHOR_ODDS) / (1 - s + s * ANCHOR_ODDS)
}

export const formatScore = (p: number, scale: ScoreScale) => `${Math.round(scoreToPercent(p, scale))}%`

/** A concept's threshold scale follows its active scorer. */
export const conceptScale = (g: ModelGroup): ScoreScale => (g.data.learned ? 'linear' : 'zero_shot')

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
