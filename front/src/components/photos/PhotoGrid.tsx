import {Fragment, useCallback, useEffect, useMemo, useState} from 'react'
import {TERMS} from '@/lib/terms'
import axios from 'axios'
import {ChevronRight, FolderOpen} from 'lucide-react'
import {useHierarchies, useHierarchyBrowse} from '@/hooks/useHierarchies'
import {useGalleryParams} from '@/hooks/useGalleryParams'
import {usePictures} from '@/hooks/usePictures'
import {useTimelineView} from '@/hooks/useTimelineView'
import {useBatchEditTags, useTagTree} from '@/hooks/useTags'
import {type SelectionScope, useSelectionStore} from '@/stores/selection'
import {areSiblings, useTagDragStore} from '@/stores/tagDrag'
import {useFixReference} from '@/stores/fixReference'
import {useGridItems} from '@/stores/gridItems'
import {useTimelineExpansion} from '@/stores/timelineExpansion'
import {apiErrorMessage} from '@/api/client'
import {cn} from '@/lib/utils'
import {display, type TagNode, type TrashView} from '@/lib/tagTree'
import type {PictureFilters} from '@/lib/types'
import {TagFilterBar} from '@/components/tags/TagFilterBar'
import {TagDropDialog, type TagDrop, undoAction} from '@/components/tags/TagDropDialog'
import {GroupedGridProvider, useGroupedGrid} from './grouped/GroupedGridContext'
import {FlatStream, GridLightbox} from './grouped/FlatStream'
import {useGridVariant} from './grouped/PhotoCards'
import {TagStream} from './grouped/TagStream'
import {EmptyLibrary} from '@/components/onboarding/EmptyLibrary'
import {TrashToggle} from './TrashToggle'
import {IssuesFilter} from './IssuesFilter'
import {ScopeToggle} from './ScopeToggle'
import {SortMenu} from './SortMenu'
import {ViewMenu} from './ViewMenu'
import {DateFilter} from './DateFilter'
import {SearchFilter} from './SearchFilter'
import {SelectionActionBar} from './batch/SelectionActionBar'
import {TrashShortcut} from './batch/TrashShortcut'
import {ReferenceBar} from './fix/ReferenceBar'
import {toast} from 'sonner'

/** Breadcrumb for the active hierarchy directory; segments are clickable. */
function HierarchyBreadcrumb() {
    const {params, update} = useGalleryParams()
    const {data: hierarchies} = useHierarchies()
    const name = hierarchies?.find((h) => h.id === params.hierarchy)?.name ?? TERMS.hierarchy
    const segments = params.hpath ? params.hpath.split('/') : []

    return (
        <div className="flex flex-wrap items-center gap-1 text-sm">
            <FolderOpen className="mr-1 h-4 w-4 shrink-0 text-muted-foreground"/>
            <button
                onClick={() => update({hpath: ''})}
                className={cn('rounded px-1 hover:bg-muted', !params.hpath ? 'font-medium text-foreground' : 'text-muted-foreground')}
            >
                {name}
            </button>
            {segments.map((seg, i) => {
                const path = segments.slice(0, i + 1).join('/')
                const isLast = i === segments.length - 1
                return (
                    <Fragment key={path}>
                        <ChevronRight className="h-3.5 w-3.5 shrink-0 text-muted-foreground/60"/>
                        <button
                            onClick={() => update({hpath: path})}
                            className={cn('rounded px-1 hover:bg-muted', isLast ? 'font-medium text-foreground' : 'text-muted-foreground')}
                        >
                            {seg}
                        </button>
                    </Fragment>
                )
            })}
        </div>
    )
}

/** Hierarchy browse keeps today's flat rendering — it has its own directory structure (§10.9). */
function HierarchyStream({filters}: { filters: PictureFilters }) {
    const {params} = useGalleryParams()
    const variant = useGridVariant()
    const q = useHierarchyBrowse(params.hierarchy, params.hpath, filters, {enabled: true, variant})
    return <FlatStream sectionKey="hierarchy" query={q} empty="This directory has no photos."/>
}

/** A semantic search (feature 40 §13): one flat ranking, the gallery's filters applied. */
function SearchStream({filters}: { filters: PictureFilters }) {
    const variant = useGridVariant()
    const q = usePictures(filters, {enabled: true, variant})
    // The reference ranks first (score ≈ 1); the header already shows it.
    const data = useMemo(
        () => q.data && filters.similarTo
            ? {pages: q.data.pages.map((p) => ({...p, items: p.items.filter((i) => i.id !== filters.similarTo)}))}
            : q.data,
        [q.data, filters.similarTo],
    )
    return (
        <>
            <p className="mb-2 text-xs text-muted-foreground max-md:px-1.5 max-md:pt-1.5">Ranked by resemblance; only processed pictures are searched.</p>
            <FlatStream sectionKey="search" query={{...q, data}} empty="No processed picture matches these filters."
                        errorTitle="Search failed" describeError={searchError} dimmed={q.isPlaceholderData}/>
        </>
    )
}

function searchError(e: unknown): string {
    const status = axios.isAxiosError(e) ? e.response?.status : undefined
    if (status === 503) return 'The text encoder is unavailable right now; try again in a moment.'
    if (status === 409) return 'This picture is not processed yet; try again once it is.'
    if (status === 404) return 'This picture is in the trash or no longer yours.'
    return apiErrorMessage(e)
}

/**
 * Selection plumbing shared by every stream: it reads the **flattened** visible order from the
 * context rather than any one section's slice (§8), so shift-click spans groups and the lightbox
 * continues from the end of one group into the next.
 */
function GridPlumbing({collapsedGroups}: { collapsedGroups: number }) {
    const {params, searching} = useGalleryParams()
    const {selectionFilter} = useTimelineView()
    const {items, hasMore} = useGroupedGrid()
    // A search ranking is no set: select-all takes the loaded ids (feature 40 §19, phase 9).
    const searchIds = useMemo(() => (searching ? items.map((i) => i.id) : null), [searching, items])
    const scope: SelectionScope = searchIds ?? selectionFilter
    const referenceActive = useFixReference((s) => s.active)

    const setSelection = useSelectionStore((s) => s.setSelection)
    const selectAll = useSelectionStore((s) => s.selectAll)
    const queueLand = useSelectionStore((s) => s.queueLand)
    const pendingLand = useSelectionStore((s) => s.pendingLand)
    const clear = useSelectionStore((s) => s.clear)

    // Publish the loaded, sorted grid so the fix panels can scan for grid-local anchors (30 §5.2).
    const setGridItems = useGridItems((s) => s.setItems)
    useEffect(() => setGridItems(items), [items, setGridItems])

    // ⌘/Ctrl+A selects everything matching the current view, unless focus is in a field.
    useEffect(() => {
        const onKey = (e: KeyboardEvent) => {
            if (!(e.metaKey || e.ctrlKey) || e.key.toLowerCase() !== 'a') return
            const t = e.target as HTMLElement | null
            if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) return
            // In the reference-picking phase, ⌘A would hijack the reference set — ignore it.
            if (useFixReference.getState().active) return
            e.preventDefault()
            selectAll(scope)
        }
        window.addEventListener('keydown', onKey)
        return () => window.removeEventListener('keydown', onKey)
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [scope])

    // Any view change clears the selection: a select-all's membership would no longer match. Toggling
    // `subtag` ↔ `all` shares a filter, so it correctly preserves the selection (§7).
    // Exception: the fix tools queued a "land here" intent — keep it through the clear; the consume
    // effect below resolves it once the restored grid has loaded.
    const filterSig = JSON.stringify(searching ? [selectionFilter, params.semantic, params.similarTo] : selectionFilter)
    useEffect(() => {
        if (useSelectionStore.getState().pendingLand !== null) return
        clear()
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [filterSig])

    // Resolve a queued land intent (Apply / Skip / Cancel returning from the reference phase).
    //
    // Timing is the whole game here. Exiting the phase flips the reference store out (a Zustand
    // update) but restores the URL through React Router — these land in **separate commits**. So in
    // the first commit `referenceActive` is already false while the view is still the reference grid;
    // resolving then would pick against the wrong grid and, worse, null `pendingLand` so the *next*
    // commit's view-change clear wipes the fresh selection. We therefore wait until the on-screen
    // view actually matches the intent's `destSig`. `destSig === null` means no restore is pending.
    useEffect(() => {
        if (!pendingLand || referenceActive) return
        const {anchorId, advance, destSig} = pendingLand
        if (destSig != null && destSig !== filterSig) return
        if (advance && params.fix) {
            if (!items.length) return
            const idx = items.findIndex((i) => i.id === anchorId)
            const rest = idx === -1 ? items : items.slice(idx + 1)
            const next = rest.find((i) => !i.deleted_at && (params.fix === 'gps' ? !i.has_gps : !i.captured_at))
            if (!next) toast.info('No more pictures to land on.')
            setSelection([next ? next.id : anchorId])
        } else {
            setSelection([anchorId])
        }
        queueLand(null)
    }, [pendingLand, referenceActive, filterSig, items, params.fix, setSelection, queueLand])

    return (
        <>
            <GridLightbox/>
            {referenceActive
                ? <ReferenceBar/>
                : <SelectionActionBar scope={scope} collapsedGroups={collapsedGroups} partial={!!searchIds && hasMore}/>}
        </>
    )
}

export function PhotoGrid() {
    const {filters, params, searching} = useGalleryParams()
    const view = useTimelineView()
    const {tree, names} = useTagTree(params.trash as TrashView)
    const isBrowsing = !!params.hierarchy
    const clear = useSelectionStore((s) => s.clear)
    const drag = useTagDragStore()
    const edit = useBatchEditTags()
    const [drop, setDrop] = useState<TagDrop | null>(null)

    // Counts come from the unfiltered tag payload, so a cross-cutting filter makes them wrong (§5).
    const hideCounts = params.include.length > 0 || params.exclude.length > 0

    const rootNode = useMemo(
        () => (view.root ? findNode(tree, view.root) : null),
        [tree, view.root],
    )

    // ⌘A selects the subtree, not the visible set (§7) — `include: [T]` covers photos inside blocks
    // that are not on screen, so the selection bar says how many groups that is.
    const overrides = useTimelineExpansion((s) => s.overrides)
    const collapsedGroups =
        view.mode === 'subtag'
            ? (rootNode ? rootNode.children : tree).filter((c) => !overrides[c.path]).length
            : 0

    // Dropping photos on a subtag block is the same action as dropping on a tree row (34 §9) — but
    // here the drag started *inside* a tag, so "sibling" is defined and the dialog can offer to
    // remove the source tag.
    const onDropOnTag = useCallback(
        (target: TagNode) => {
            if (!drag.selection) return
            const payload: TagDrop = {
                selection: drag.selection,
                count: drag.count,
                sourceTag: drag.sourceTag,
                targetTag: target.path,
                targetName: target.name,
                sourceName: drag.sourceTag ? display(drag.sourceTag, names) : null,
            }
            drag.end()
            const silent =
                payload.count === 1 &&
                !(payload.sourceTag && areSiblings(payload.sourceTag, payload.targetTag))
            if (!silent) return setDrop(payload)
            edit.mutate(
                {selection: payload.selection, add_tags: [payload.targetTag]},
                {
                    onSuccess: () => toast.success(`Added to ${payload.targetName}`, undoAction(payload, null, edit)),
                    onError: (e) => toast.error(apiErrorMessage(e)),
                },
            )
        },
        [drag, edit, names],
    )

    // The padding is *inside* the scroll container, not on it: a sticky header offset from the top of a
    // padded scrollport leaves a strip of scrolling photos above it. Here the padding scrolls away
    // instead, and headers bleed back out of it horizontally (`--stream-pad`). `min-h-full` keeps the
    // click-to-clear target covering the whole viewport even when the grid is short.
    // Below md the document scrolls under the app bar: headers pin beneath it, `isolate` keeps them under it.
    const body = (
        <div className="md:h-full md:overflow-y-auto">
            <div className="isolate min-h-full p-grid [--stream-pad:var(--spacing-grid)] max-md:[--sticky-base:var(--spacing-topbar)]"
                 onMouseDown={(e) => e.target === e.currentTarget && clear()}>
                {searching ? (
                    <SearchStream filters={filters}/>
                ) : isBrowsing ? (
                    <HierarchyStream filters={filters}/>
                ) : (
                    <>
                    {!view.root && <EmptyLibrary/>}
                    <TagStream
                        path={view.root}
                        node={rootNode}
                        order={[0]}
                        trash={params.trash as TrashView}
                        bucketCtx={view.bucketCtx}
                        base={filters}
                        hideCounts={hideCounts}
                        onDropOnTag={onDropOnTag}
                        // The view root reads its mode and grouping from `useTimelineView`, which is
                        // where fix mode's pin is resolved — `direct` survives it, only `subtag` does not (§9).
                        modeOverride={view.mode}
                        groupingOverride={view.grouping}
                    />
                    </>
                )}
            </div>
            <GridPlumbing collapsedGroups={collapsedGroups}/>
        </div>
    )

    // A single header row tops the grid: on the left the active hierarchy breadcrumb, or (flat view)
    // the tag-filter breadcrumb of active include/exclude chips; on the right the view controls.
    return (
        <>
            <div className="flex h-full min-h-0 flex-col">
                {/* `mr-auto` on the breadcrumb (content-sized, not flex-1) pushes the control cluster
                    right and lets it wrap to the next line when a long breadcrumb leaves no room. */}
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 border-b border-border px-3 py-1.5">
                    <div className="mr-auto min-w-0 max-w-full">
                        {isBrowsing ? <HierarchyBreadcrumb/> : <TagFilterBar/>}
                    </div>
                    <div className="flex flex-wrap items-center gap-1.5 pointer-coarse:[&_button]:min-h-10" data-tour="grid-header">
                        {(!isBrowsing || searching) && <SearchFilter/>}
                        <DateFilter/>
                        <IssuesFilter/>
                        <ScopeToggle/>
                        <TrashToggle/>
                        {!searching && <ViewMenu/>}
                        {!searching && <SortMenu/>}
                    </div>
                </div>
                <div className="min-h-0 flex-1">
                    <GroupedGridProvider>{body}</GroupedGridProvider>
                </div>
            </div>
            <TagDropDialog drop={drop} onClose={() => setDrop(null)}/>
            <TrashShortcut/>
        </>
    )
}

function findNode(nodes: TagNode[], path: string): TagNode | null {
    for (const n of nodes) {
        if (n.path === path) return n
        if (path.startsWith(`${n.path}.`)) return findNode(n.children, path)
    }
    return null
}
