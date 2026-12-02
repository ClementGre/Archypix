import {useCallback, useMemo} from 'react'
import {useLocation, useNavigate, useSearchParams} from 'react-router-dom'
import type {FixMode, PictureFilters, PresenceFilter, SortField, SortOrder, TrashFilter,} from '@/lib/types'
import {scopeParams} from '@/lib/scopeParams'
import {useSensitiveListFilter} from '@/hooks/useSensitive'
import {useUnsavedChanges} from '@/stores/unsavedChanges'

export type Scope = 'all' | 'owned' | 'shared'
export type LeftPanelTab = 'tags' | 'incoming' | 'outgoing' | 'hierarchies'

/** Decoded view of the gallery's URL state. */
export interface GalleryParams {
    /** The **view root**: the tag whose subtree structures the view; absent ⇒ the root, `''` (§7). */
    tag: string | null
    /** Cross-cutting AND filters applied to every query in the view (`inc`). */
    include: string[]
    /** Cross-cutting NOT filters, likewise (`exc`). */
    exclude: string[]
    scope: Scope
    /** Trash-membership state: `exclude` (default) | `include` | `only` (trash view). */
    trash: TrashFilter
    sort: SortField
    order: SortOrder
    capturedAfter: string | null
    capturedBefore: string | null
    /** Presence filters (feature 29 §4). */
    gps: PresenceFilter
    captureDate: PresenceFilter
    missingAny: boolean
    /** Proximity-sort references (feature 29 §6): used when `sort` is `time_near`/`geo_near`. */
    nearTime: string | null
    nearLat: number | null
    nearLng: number | null
    panel: LeftPanelTab
    /** Incoming share to highlight in the left panel (transient cross-link). */
    share: string | null
    /** Active hierarchy id — when set, the center grid browses it instead of the flat list. */
    hierarchy: string | null
    /** Directory path within the active hierarchy (slash-separated names, '' = root). */
    hpath: string
    /** Hierarchy id whose config editor occupies the center view (overrides the grid). */
    hedit: string | null
    /** Photos-fix mode (feature 30 §3): `gps` | `date` | null (off). Highlights problem pictures. */
    fix: FixMode | null
    /** `/search` only (feature 40 §13): the text query (`q`) or the "more like this" picture (`sim`). */
    semantic: string | null
    similarTo: string | null
}

/** Patch applied to the URL state; omitted keys are left unchanged. */
export interface GalleryParamsPatch {
    tag?: string | null
    include?: string[]
    exclude?: string[]
    scope?: Scope
    trash?: TrashFilter
    sort?: SortField
    order?: SortOrder
    capturedAfter?: string | null
    capturedBefore?: string | null
    gps?: PresenceFilter
    captureDate?: PresenceFilter
    missingAny?: boolean
    nearTime?: string | null
    nearLat?: number | null
    nearLng?: number | null
    panel?: LeftPanelTab
    share?: string | null
    hierarchy?: string | null
    hpath?: string
    hedit?: string | null
    fix?: FixMode | null
    semantic?: string | null
    similarTo?: string | null
}

/** Patch keys that ask for a picture view, so they close the hierarchy editor. */
const VIEW_KEYS: (keyof GalleryParamsPatch)[] = ['tag', 'include', 'exclude', 'hierarchy', 'hpath']

const closesEditor = (patch: GalleryParamsPatch) =>
    'hedit' in patch ? true : VIEW_KEYS.some((k) => k in patch)

/** The gallery workspace's routes: the browse view and the search view share its URL state. */
export const isGalleryPath = (pathname: string) => pathname === '/' || pathname === '/search'

/** Search has one sort and no hierarchy or fix mode, so asking for one returns to the gallery. */
const leavesSearch = (patch: GalleryParamsPatch) =>
    'sort' in patch || !!patch.fix || !!patch.hedit || !!patch.hierarchy

const DEFAULT_SORT: SortField = 'captured_at'
const DEFAULT_ORDER: SortOrder = 'desc'

/** Decode a comma-separated URL list into a trimmed, non-empty array. */
const splitList = (raw: string | null): string[] =>
    raw ? raw.split(',').map((s) => s.trim()).filter(Boolean) : []
/** Encode an array back to a comma list (or `null` to drop the param when empty). */
const joinList = (xs: string[] | undefined): string | null => (xs && xs.length ? xs.join(',') : null)

/**
 * Single source of truth for the gallery view: all filters, sort, search query
 * and the active left-panel tab live in the URL so the view is shareable and
 * survives back/forward navigation.
 */
export function useGalleryParams() {
    const [sp, setSp] = useSearchParams()
    const {pathname} = useLocation()
    const navigate = useNavigate()

    const params: GalleryParams = useMemo(
        () => ({
            tag: sp.get('tag'),
            include: splitList(sp.get('inc')),
            exclude: splitList(sp.get('exc')),
            scope: (sp.get('scope') as Scope) || 'all',
            trash: (sp.get('trash') as TrashFilter) || 'exclude',
            sort: (sp.get('sort') as SortField) || DEFAULT_SORT,
            order: (sp.get('order') as SortOrder) || DEFAULT_ORDER,
            capturedAfter: sp.get('after'),
            capturedBefore: sp.get('before'),
            gps: (sp.get('gps') as PresenceFilter) || 'any',
            captureDate: (sp.get('cdate') as PresenceFilter) || 'any',
            missingAny: sp.get('issue') === '1',
            nearTime: sp.get('nt'),
            nearLat: sp.has('nlat') ? Number(sp.get('nlat')) : null,
            nearLng: sp.has('nlng') ? Number(sp.get('nlng')) : null,
            panel: (sp.get('panel') as LeftPanelTab) || 'tags',
            share: sp.get('share'),
            hierarchy: sp.get('hierarchy'),
            hpath: sp.get('hpath') ?? '',
            hedit: sp.get('hedit'),
            fix: (sp.get('fix') as FixMode) || null,
            semantic: sp.get('q'),
            similarTo: sp.get('sim'),
        }),
        [sp],
    )
    const searching = pathname === '/search'

    const update = useCallback(
        (patch: GalleryParamsPatch, opts?: { replace?: boolean; path?: '/' | '/search' }) => {
            const target = opts?.path ?? (pathname === '/search' && !leavesSearch(patch) ? '/search' : '/')
            const write = (prev: URLSearchParams) => {
                const next = new URLSearchParams(prev)
                if (target === '/') {
                    next.delete('q')
                    next.delete('sim')
                }
                // A new search closes the viewer: its picture may not be in the results.
                if ('semantic' in patch || 'similarTo' in patch) next.delete('view')
                if (!('hedit' in patch) && closesEditor(patch)) next.delete('hedit')
                const setOrDelete = (key: string, value: string | null | undefined, isDefault: boolean) => {
                    if (value == null || value === '' || isDefault) next.delete(key)
                    else next.set(key, value)
                }
                if ('tag' in patch) setOrDelete('tag', patch.tag, false)
                if ('include' in patch) setOrDelete('inc', joinList(patch.include), false)
                if ('exclude' in patch) setOrDelete('exc', joinList(patch.exclude), false)
                if ('scope' in patch) setOrDelete('scope', patch.scope, patch.scope === 'all')
                if ('trash' in patch) setOrDelete('trash', patch.trash, patch.trash === 'exclude')
                if ('sort' in patch) setOrDelete('sort', patch.sort, patch.sort === DEFAULT_SORT)
                if ('order' in patch) setOrDelete('order', patch.order, patch.order === DEFAULT_ORDER)
                if ('capturedAfter' in patch) setOrDelete('after', patch.capturedAfter, false)
                if ('capturedBefore' in patch) setOrDelete('before', patch.capturedBefore, false)
                if ('gps' in patch) setOrDelete('gps', patch.gps, patch.gps === 'any')
                if ('captureDate' in patch) setOrDelete('cdate', patch.captureDate, patch.captureDate === 'any')
                if ('missingAny' in patch) setOrDelete('issue', patch.missingAny ? '1' : null, false)
                if ('nearTime' in patch) setOrDelete('nt', patch.nearTime, false)
                if ('nearLat' in patch) setOrDelete('nlat', patch.nearLat?.toString(), false)
                if ('nearLng' in patch) setOrDelete('nlng', patch.nearLng?.toString(), false)
                if ('panel' in patch) setOrDelete('panel', patch.panel, patch.panel === 'tags')
                if ('share' in patch) setOrDelete('share', patch.share, false)
                if ('hierarchy' in patch) setOrDelete('hierarchy', patch.hierarchy, false)
                if ('hpath' in patch) setOrDelete('hpath', patch.hpath, false)
                if ('hedit' in patch) setOrDelete('hedit', patch.hedit, false)
                if ('fix' in patch) setOrDelete('fix', patch.fix, false)
                if ('semantic' in patch) setOrDelete('q', patch.semantic?.trim(), false)
                if ('similarTo' in patch) setOrDelete('sim', patch.similarTo, false)
                return next
            }
            // Switching between browse and search keeps the filters; off the gallery (a picture panel
            // on a model page), a view change opens it fresh.
            const cross = () => {
                const base = new URLSearchParams(isGalleryPath(pathname) ? window.location.search : undefined)
                base.delete('view')
                return `${target}?${write(base)}`
            }
            const apply = () => target === pathname
                ? setSp(write, {replace: opts?.replace})
                : navigate(cross(), {replace: opts?.replace})
            const {owner, guard} = useUnsavedChanges.getState()
            const leaving = owner?.startsWith('hierarchy:') && closesEditor(patch) && owner !== `hierarchy:${patch.hedit}`
            if (leaving) guard(apply)
            else apply()
        },
        [setSp, pathname, navigate],
    )

    const clearFilters = useCallback(() => {
        update(
            {
                tag: null,
                include: [],
                exclude: [],
                scope: 'all',
                trash: 'exclude',
                sort: DEFAULT_SORT,
                order: DEFAULT_ORDER,
                capturedAfter: null,
                capturedBefore: null,
                gps: 'any',
                captureDate: 'any',
                missingAny: false,
                nearTime: null,
                nearLat: null,
                nearLng: null,
            },
            {replace: false},
        )
    }, [update])

    // Hierarchy listings have no primary tag, so the flagged-scope exception never applies (§3.2).
    const sensitive = useSensitiveListFilter(params.hierarchy ? null : params.tag)

    const filters: PictureFilters = useMemo(
        () => ({
            tag: params.tag,
            include: params.include,
            exclude: params.exclude,
            scope: params.scope,
            trash: params.trash,
            capturedAfter: params.capturedAfter,
            capturedBefore: params.capturedBefore,
            gps: params.gps,
            captureDate: params.captureDate,
            missingAny: params.missingAny,
            sensitive,
            ...(searching
                ? {sort: 'semantic_near' as const, semantic: params.semantic, similarTo: params.similarTo}
                : {
                    sort: params.sort,
                    order: params.order,
                    nearTime: params.nearTime,
                    nearLat: params.nearLat,
                    nearLng: params.nearLng,
                    // Date-fix mode floats undated pictures to the top so they surface for fixing (feature 30 §4).
                    undatedFirst: params.fix === 'date',
                }),
        }),
        [params, sensitive, searching],
    )

    const hasActiveFilters =
        !!params.tag ||
        params.include.length > 0 ||
        params.exclude.length > 0 ||
        params.scope !== 'all' ||
        params.trash !== 'exclude' ||
        !!params.capturedAfter ||
        !!params.capturedBefore ||
        params.gps !== 'any' ||
        params.captureDate !== 'any' ||
        params.missingAny

    /** The scope arm shared by both `PictureFilter` kinds. Proximity sorts don't apply to a
     *  selection (§7); only presence filters carry over. */
    const scopeFilter = useMemo(() => scopeParams(filters), [filters])

    return {params, filters, scopeFilter, update, clearFilters, hasActiveFilters, searching}
}

/** "More like this" (feature 40 §13): rank by similarity to a picture, keeping the scope, trash and
 *  date filters but not the tag, presence or hierarchy ones, like feature 29's "Nearby". */
export function useMoreLikeThis() {
    const {update} = useGalleryParams()
    return useCallback(
        (pictureId: string) => update({
            similarTo: pictureId,
            semantic: null,
            tag: null,
            include: [],
            exclude: [],
            gps: 'any',
            captureDate: 'any',
            missingAny: false,
            hierarchy: null,
            hpath: '',
            fix: null,
        }, {path: '/search'}),
        [update],
    )
}
