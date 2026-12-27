import {type DragEvent, useEffect, useMemo, useRef, useState} from 'react'
import {Link} from 'react-router-dom'
import {useQueryClient} from '@tanstack/react-query'
import {
    ArrowDown,
    ArrowDownUp,
    ArrowUp,
    Ban,
    Check,
    ChevronDown,
    ChevronRight,
    ChevronUp,
    Download,
    Hash,
    Images,
    Link2,
    Loader2,
    Lock,
    MoreHorizontal,
    Pencil,
    Plus,
    Share2,
} from 'lucide-react'
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuRadioGroup,
    DropdownMenuRadioItem,
    DropdownMenuSeparator,
    DropdownMenuSub,
    DropdownMenuSubContent,
    DropdownMenuSubTrigger,
    DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {useBatchEditTags, useTagTree, useWriteTagMeta} from '@/hooks/useTags'
import {EditTagDialog} from '@/components/tags/EditTagDialog'
import {NewTagDialog} from '@/components/tags/NewTagDialog'
import {TagDropDialog, type TagDrop, undoAction} from '@/components/tags/TagDropDialog'
import {TagShareBadge, useTagShareIndex} from '@/components/tags/TagShareBadge'
import {CreateShareDialog} from '@/components/shares/CreateShareDialog'
import {PublicShareDialog} from '@/components/shares/PublicShareDialog'
import {GalleryLink} from '@/components/common/AppLink'
import {isPlainClick} from '@/hooks/useAppNavigate'
import {type GalleryParamsPatch, useGalleryParams} from '@/hooks/useGalleryParams'
import {apiErrorMessage} from '@/api/client'
import {queryKeys} from '@/lib/constants'
import {collidingNames, countsFor, display, initialOrderWrites, reorderWrites, type TagNode, TILE_WIDTH, type TrashView} from '@/lib/tagTree'
import type {TagMeta, TagOrder} from '@/lib/types'
import {SubtagDisplayChoices, SubtagDisplaySubmenu} from '@/components/tags/SubtagDisplayMenu'
import {ShapedCover} from '@/components/photos/CoverThumb'
import {flushTagMetaFor} from '@/lib/tagMetaQueue'
import {areSiblings, useTagDragStore} from '@/stores/tagDrag'
import {useDownloadStore} from '@/stores/download'
import {selectionDownload} from '@/api/pictures'
import {useSensitiveFilterOf} from '@/hooks/useSensitive'
import {cn, TagPath} from '@/lib/utils'
import {useExpanded, useTreeExpansion} from '@/stores/treeExpansion'
import {toast} from 'sonner'

/** Membership of a tag in the current compound filter. */
interface TagState {
    included: boolean
    excluded: boolean
}

/** How a parent's children sort (34 §7). Manual and alphabetical coincide until the first drag. */
const ORDERS: { value: TagOrder; label: string }[] = [
    {value: 'manual', label: 'Custom order'},
    {value: 'display_name', label: 'Display name'},
    {value: 'path', label: 'Tag name'},
    {value: 'date_from', label: 'Start date'},
    {value: 'date_to', label: 'End date'},
    {value: 'count', label: 'Number of pictures'},
]

function ancestorsOf(path: string | null): Set<string> {
    const set = new Set<string>()
    if (!path) return set
    let prefix = ''
    for (const label of path.split('.')) {
        prefix = prefix ? `${prefix}.${label}` : label
        set.add(prefix)
    }
    return set
}

interface TagActions {
    hrefOf: (path: string) => string
    pick: (path: string) => void
    quickToggleInclude: (path: string) => void
    toggleInclude: (path: string) => void
    toggleExclude: (path: string) => void
    remove: (path: string) => void
    edit: (path: string) => void
    newChild: (path: string | null) => void
    reorder: (path: string | null) => void
    setOrder: (path: string | null, order: TagOrder) => void
    setOrderDesc: (path: string | null, desc: boolean) => void
    share: (path: string) => void
    publicShare: (path: string) => void
    download: (node: TagNode) => void
    drop: (target: TagNode) => void
    move: (siblings: TagNode[], index: number, delta: number) => void
}

interface OrderProps {
    path: string | null
    current: TagOrder
    desc: boolean
    actions: TagActions
}

/** The order choices themselves; `manual` additionally offers the explicit reorder mode (34 §7). */
function OrderChoices({path, current, desc, actions}: OrderProps) {
    return (
        <>
            <DropdownMenuRadioGroup value={current} onValueChange={(v) => actions.setOrder(path, v as TagOrder)}>
                {ORDERS.map((o) => (
                    <DropdownMenuRadioItem key={o.value} value={o.value}>{o.label}</DropdownMenuRadioItem>
                ))}
            </DropdownMenuRadioGroup>
            <DropdownMenuSeparator/>
            <DropdownMenuRadioGroup value={desc ? 'desc' : 'asc'}
                                    onValueChange={(v) => actions.setOrderDesc(path, v === 'desc')}>
                <DropdownMenuRadioItem value="asc">Ascending</DropdownMenuRadioItem>
                <DropdownMenuRadioItem value="desc">Descending</DropdownMenuRadioItem>
            </DropdownMenuRadioGroup>
            <DropdownMenuSeparator/>
            <DropdownMenuItem onClick={() => actions.reorder(path)}>
                <ArrowDownUp className="mr-2 h-3.5 w-3.5"/>
                Reorder manually…
            </DropdownMenuItem>
        </>
    )
}

/** The same choices as a submenu, for a node's `…` menu. */
function OrderSubmenu(props: OrderProps) {
    return (
        <DropdownMenuSub>
            <DropdownMenuSubTrigger>
                <ArrowDownUp className="mr-2 h-3.5 w-3.5"/>
                Sort subtags by
            </DropdownMenuSubTrigger>
            <DropdownMenuSubContent>
                <OrderChoices {...props} />
            </DropdownMenuSubContent>
        </DropdownMenuSub>
    )
}

/** Per-tag filter toggles plus the structural actions, in a `…` menu. Replaces by the pictures count when not hovered/small screen */
function TagMenu({count, state, actions, node}: { count: number, state: TagState; actions: TagActions; node: TagNode }) {
    return (
        <DropdownMenu>
            <DropdownMenuTrigger asChild>
                <button
                    // `min-w-5` so a wide count is not clipped by the icon's footprint; the group is
                    // what lets the two swap while the menu is open.
                    className="group/menu relative z-[1] flex h-5 min-w-5 shrink-0 items-center justify-center rounded px-0.5 text-muted-foreground/60 hover:bg-muted hover:text-foreground"
                    aria-label="Tag options"
                >
                    <span className="hidden text-[11px] tabular-nums text-muted-foreground md:inline md:group-hover:hidden group-data-[state=open]/menu:md:hidden">
                        {count}
                    </span>
                    {/* Always visible on touch, where there is no hover to reveal it. */}
                    <MoreHorizontal className="h-3.5 w-3.5 md:hidden md:group-hover:block group-data-[state=open]/menu:md:block"/>
                </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="w-56">
                {/* The row shows only the display name, so this is where the ltree path stays
                    visible — the rule is that it is never hidden on a surface that writes it (§5). */}
                <div className="border-b border-border px-2 pb-1.5">
                    <p className="truncate text-xs font-medium">{node.name}</p>
                    <p className="truncate font-mono text-[10px] text-muted-foreground"
                       title={TagPath.toDisplay(node.path)}>
                        {TagPath.toDisplay(node.path)}
                    </p>
                </div>
                <DropdownMenuItem onClick={() => actions.toggleInclude(node.path)}>
                    <Plus className="mr-2 h-3.5 w-3.5"/>
                    {state.included ? 'Remove include' : 'Include'}
                    {state.included && <Check className="ml-auto h-3.5 w-3.5"/>}
                </DropdownMenuItem>
                <DropdownMenuItem onClick={() => actions.toggleExclude(node.path)}>
                    <Ban className="mr-2 h-3.5 w-3.5"/>
                    {state.excluded ? 'Remove exclude' : 'Exclude'}
                    {state.excluded && <Check className="ml-auto h-3.5 w-3.5"/>}
                </DropdownMenuItem>
                <DropdownMenuSeparator/>
                <DropdownMenuItem onClick={() => actions.newChild(node.path)}>
                    <Plus className="mr-2 h-3.5 w-3.5"/>
                    New subtag…
                </DropdownMenuItem>
                <OrderSubmenu path={node.path} current={node.meta?.children_order ?? 'manual'}
                              desc={node.meta?.children_order_desc ?? false} actions={actions}/>
                <SubtagDisplaySubmenu path={node.path} meta={node.meta}/>
                <DropdownMenuItem onClick={() => actions.share(node.path)}>
                    <Share2 className="mr-2 h-3.5 w-3.5"/>
                    Share this tag…
                </DropdownMenuItem>
                <DropdownMenuItem onClick={() => actions.publicShare(node.path)}>
                    <Link2 className="mr-2 h-3.5 w-3.5"/>
                    New public share link…
                </DropdownMenuItem>
                {count > 0 && (
                    <DropdownMenuItem onClick={() => actions.download(node)}>
                        <Download className="mr-2 h-3.5 w-3.5"/>
                        Download photos…
                    </DropdownMenuItem>
                )}
                <DropdownMenuItem onClick={() => actions.edit(node.path)}>
                    <Pencil className="mr-2 h-3.5 w-3.5"/>
                    Edit tag…
                </DropdownMenuItem>
            </DropdownMenuContent>
        </DropdownMenu>
    )
}

function TreeRow({
                     node,
                     parentMeta,
                     siblings,
                     index,
                     depth,
                     activeTag,
                     activeRef,
                     expanded,
                     toggle,
                     stateOf,
                     actions,
                     reorderUnder,
                     shareInfo,
                     collisions,
                     trash,
                     inheritedColor,
                     activeColor,
                 }: {
    node: TagNode
    /** Decides this row's thumbnail (`children_thumbnails`, `children_shape`). */
    parentMeta: TagMeta | null | undefined
    siblings: TagNode[]
    index: number
    depth: number
    trash: TrashView
    activeTag: string | null
    activeRef: (el: HTMLDivElement | null) => void
    expanded: Set<string>
    toggle: (path: string) => void
    stateOf: (path: string) => TagState
    actions: TagActions
    /** The parent whose children are currently in reorder mode (`''` = root level). */
    reorderUnder: string | null
    shareInfo: (path: string) => ReturnType<ReturnType<typeof useTagShareIndex>>
    collisions: Set<string>
    /** The nearest coloured ancestor's colour, carried by a tag with none of its own. */
    inheritedColor: string | null
    /** The active tag's effective colour, for the "holds the active tag" dot. */
    activeColor: string | null
}) {
    const hasChildren = node.children.length > 0
    const isOpen = expanded.has(node.path)
    const isActive = activeTag === node.path
    const st = stateOf(node.path)
    const dragging = useTagDragStore((s) => s.selection !== null)
    const [over, setOver] = useState(false)
    const parentPath = node.path.slice(0, Math.max(0, node.path.lastIndexOf('.')))
    const reordering = reorderUnder !== null && reorderUnder === parentPath
    // `SharedToMe.*` is structural — photos can never be dropped onto it (§9).
    const droppable = dragging && !TagPath.isProtected(node.path)
    const count = countsFor(node, trash).count
    const empty = count === 0
    const ownColor = node.meta?.color ?? null
    const color = ownColor ?? inheritedColor
    // Collapsed over the active tag: the row stands in for it (the tree never expands on a click).
    const holdsActive = !isOpen && !!activeTag && activeTag.startsWith(`${node.path}.`)
    // A coloured row keeps its own colour when selected — deeper tint, solid accent, bolder text —
    // rather than swapping to the primary accent, which reads as a different tag.
    const tint = st.excluded ? null : color
    const hasBar = !!(ownColor || (depth === 0 && !color)) && !st.excluded
    const thumb = parentMeta?.children_thumbnails ? parentMeta.children_shape : null

    return (
        <div className="relative">
            {/* One bar per own-coloured tag (grey for an uncoloured top-level one), spanning the tag's row
                and, when open, its whole group; depth staggers them so nested bars sit side by side.
                Inherited colours get none — the ancestor's bar already covers them. */}
            {hasBar && (
                <span aria-hidden className="pointer-events-none absolute inset-y-0.5 z-10 w-[3px] rounded-full"
                      style={{
                          left: depth * 12 + 2,
                          backgroundColor: ownColor ?? 'var(--color-muted-foreground)',
                          opacity: ownColor ? 0.7 : 0.35,
                      }}/>
            )}
            <div
                ref={isActive ? activeRef : undefined}
                onDragOver={(e: DragEvent) => {
                    if (!dragging) return
                    e.preventDefault()
                    e.dataTransfer.dropEffect = droppable ? 'copy' : 'none'
                    setOver(droppable)
                }}
                onDragLeave={() => setOver(false)}
                onDrop={(e: DragEvent) => {
                    setOver(false)
                    if (!droppable) return
                    e.preventDefault()
                    actions.drop(node)
                }}
                className={cn(
                    'group relative flex items-center gap-1 rounded-md py-1 pr-1 text-sm',
                    st.excluded
                        ? 'text-destructive/80 line-through'
                        : tint
                            ? cn('text-foreground', st.included && 'font-medium')
                            : st.included
                                ? 'bg-primary/10 text-primary'
                                : 'text-foreground hover:bg-muted',
                    over && 'ring-2 ring-primary ring-inset',
                    dragging && !droppable && 'cursor-not-allowed opacity-50',
                )}
                // The colour reads as a left accent on the row plus a tint on the hash, rather than
                // a bare dot standing in for the icon.
                style={{
                    // The row (and its hover/tint) starts right of this level's bar, content aligned either way.
                    marginLeft: depth * 12 + (hasBar ? 6 : 0),
                    paddingLeft: hasBar ? 4 : 10,
                    ...(tint && (ownColor || st.included) ? {backgroundColor: `${tint}${st.included ? '3d' : '14'}`} : {}),
                    // Included: the label takes a variant of the tag's own colour, mixed toward the
                    // theme foreground so it darkens in light mode and lightens in dark. The colour
                    // changes on selection as `text-primary` does for an uncoloured tag, and the
                    // contrast against the tint is the theme's, not the palette's.
                    ...(tint && st.included
                        ? {color: `color-mix(in oklab, ${tint} 62%, var(--color-foreground))`}
                        : {}),
                }}
            >
                <button
                    onClick={() => {
                        if (!reordering) toggle(node.path)
                    }}
                    className={cn('relative z-[1] flex h-4 w-4 shrink-0 items-center justify-center', !hasChildren && 'invisible')}
                    aria-label={isOpen ? 'Collapse' : 'Expand'}
                >
                    <ChevronRight className={cn('h-3.5 w-3.5 transition-transform', isOpen && 'rotate-90', reordering && 'opacity-20')}/>
                </button>
                <Link
                    to={actions.hrefOf(node.path)}
                    draggable={false}
                    title={TagPath.toDisplay(node.path)}
                    onClick={(e) => {
                        // Alt-click quick-toggles this tag in the include set (build "X and Y" fast).
                        const toggles = e.altKey
                        if (!toggles && !isPlainClick(e)) return
                        e.preventDefault()
                        if (reordering) return
                        if (toggles) actions.quickToggleInclude(node.path)
                        else actions.pick(node.path)
                    }}
                    className="stretched-link flex min-w-0 flex-1 items-center gap-1.5"
                >
                    {thumb ? (
                        // `h-4` fits inside the text line, so a thumbnail never makes the row taller;
                        // an excluded row keeps the slot, so labels stay aligned.
                        <span className={cn('relative flex h-4 shrink-0 items-center justify-center overflow-hidden',
                            !st.excluded && 'bg-muted', thumb === 'round' ? 'rounded-full' : 'rounded-[2px]')}
                              style={{width: 16 * (thumb === 'round' ? 1 : TILE_WIDTH[thumb])}}>
                            {st.excluded
                                ? <Ban className="h-3.5 w-3.5 opacity-70" aria-label="excluded"/>
                                : <ShapedCover node={node} shape={thumb} thumb className="absolute inset-0 h-full w-full"/>}
                        </span>
                    ) : st.excluded ? (
                        <Ban className="h-3.5 w-3.5 shrink-0 opacity-70" aria-label="excluded"/>
                    ) : (
                        <Hash
                            className={cn('h-3.5 w-3.5 shrink-0', ownColor ? 'opacity-100' : color ? 'opacity-70' : 'opacity-60')}
                            style={color ? {color} : undefined}
                        />
                    )}
                    <span className={cn('truncate', empty && 'text-muted-foreground')}>{node.name}</span>
                    {holdsActive && (
                        <span className="relative z-[1] h-1.5 w-1.5 shrink-0 rounded-full bg-muted-foreground"
                              style={activeColor ? {backgroundColor: activeColor} : undefined}
                              title="Contains the current tag"/>
                    )}
                    {node.meta?.sensitive && (
                        <Lock className="h-3 w-3 shrink-0 text-red-500" aria-label="Sensitive"/>
                    )}
                    {/* Two identically-named siblings must not be indistinguishable (§5) — that is
                        the one case where the ltree label still shows on the row. */}
                    {collisions.has(node.name) && (
                        <span className="shrink-0 truncate text-[10px] text-muted-foreground/70">{node.label}</span>
                    )}
                </Link>
                <span className="relative z-[1] flex shrink-0 empty:hidden">
                    <TagShareBadge path={node.path} info={shareInfo(node.path)} onShare={actions.share}/>
                </span>

                {reordering ? (
                    <span className="relative z-[1] flex shrink-0 items-center">
                        <button
                            className="rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-30"
                            // Auto-named people sort last whatever the order (34 §7).
                            disabled={index === 0 || node.unnamed}
                            onClick={() => actions.move(siblings, index, -1)}
                            aria-label="Move up"
                        >
                            <ChevronUp className="h-3.5 w-3.5"/>
                        </button>
                        <button
                            className="rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-30"
                            disabled={index === siblings.length - 1 || node.unnamed || siblings[index + 1].unnamed}
                            onClick={() => actions.move(siblings, index, 1)}
                            aria-label="Move down"
                        >
                            <ChevronDown className="h-3.5 w-3.5"/>
                        </button>
                    </span>
                ) : <TagMenu count={count} state={st} actions={actions} node={node}/>}

            </div>
            {hasChildren && isOpen && !reordering && (
                <div>
                    {node.children.map((child, i) => (
                        <TreeRow
                            key={child.path}
                            node={child}
                            parentMeta={node.meta}
                            siblings={node.children}
                            index={i}
                            depth={depth + 1}
                            activeTag={activeTag}
                            activeRef={activeRef}
                            expanded={expanded}
                            toggle={toggle}
                            stateOf={stateOf}
                            actions={actions}
                            reorderUnder={reorderUnder}
                            shareInfo={shareInfo}
                            collisions={collidingNames(node.children)}
                            trash={trash}
                            inheritedColor={color}
                            activeColor={activeColor}
                        />
                    ))}
                </div>
            )}
        </div>
    )
}

/** Only this tag, whatever was filtered or browsed before. */
const viewRoot = (tag: string | null): GalleryParamsPatch => ({tag, include: [], exclude: [], hierarchy: null, hpath: ''})

export function TagTree() {
    const {params, update, hrefFor} = useGalleryParams()
    // A tag whose pictures are all trashed disappears from the default view and comes back under
    // trash `include`/`only`, with its trashed counts and range (feature 34 §4, §13.9).
    const trash = params.trash as TrashView
    const {tree, metaByPath, names, isPending, isError, error} = useTagTree(trash)
    const queryClient = useQueryClient()
    const write = useWriteTagMeta()
    const shareIndex = useTagShareIndex()
    const edit = useBatchEditTags()
    const drag = useTagDragStore()

    const [editTarget, setEditTarget] = useState<string | null>(null)
    const [newTagParent, setNewTagParent] = useState<string | null | undefined>(undefined)
    const [reorderUnder, setReorderUnder] = useState<string | null>(null)
    const [shareTag, setShareTag] = useState<string | null>(null)
    const [publicShareTag, setPublicShareTag] = useState<string | null>(null)
    const [drop, setDrop] = useState<TagDrop | null>(null)

    const nameOf = (path: string) => display(path, names)

    /** The sibling set under a parent path; `''` is the root level. */
    const childrenOf = (parent: string): TagNode[] => {
        if (!parent) return tree
        let level = tree
        for (const anc of ancestorsOf(parent)) {
            const found = level.find((n) => n.path === anc)
            if (!found) return []
            if (anc === parent) return found.children
            level = found.children
        }
        return []
    }

    // The tag list can drift as the pipeline assigns/removes tags in the background; refresh it
    // on interaction so navigating the tree keeps it current.
    const refreshTags = () => void queryClient.invalidateQueries({queryKey: queryKeys.tags()})

    // Expansion lives in a session store, so it survives leaving the gallery and coming back.
    const openRows = useExpanded('tags')
    const expanded = useMemo(() => new Set(openRows), [openRows])
    const toggle = (path: string) => useTreeExpansion.getState().toggle('tags', path)

    // When the active tag changes (e.g. via a cross-link), expand its ancestors — not the tag itself,
    // only its chevron does that — so it becomes visible without collapsing what the user opened.
    useEffect(() => {
        if (params.tag) {
            const ancestors = ancestorsOf(params.tag)
            ancestors.delete(params.tag)
            useTreeExpansion.getState().expand('tags', ancestors)
        }
    }, [params.tag])

    // Nearest coloured tag on the way down to the active one (the rows inherit the same way).
    const activeColor = [...ancestorsOf(params.tag)].reverse()
        .map((p) => metaByPath.get(p)?.color).find(Boolean) ?? null

    // Scroll the active row into view once it (and its ancestors) are expanded.
    const activeRowRef = useRef<HTMLDivElement | null>(null)
    useEffect(() => {
        if (params.tag) activeRowRef.current?.scrollIntoView({block: 'nearest'})
    }, [params.tag, expanded])

    // A reorder is the one queued write whose loss would be visible, so leaving the tree flushes it
    // (§4.1, §13.8).
    useEffect(() => {
        return () => {
            if (reorderUnder !== null) flushTagMetaFor(reorderUnder)
        }
    }, [reorderUnder])

    const without = (arr: string[], p: string) => arr.filter((x) => x !== p)

    const stateOf = (path: string): TagState => ({
        included: params.tag === path || params.include.includes(path),
        excluded: params.exclude.includes(path),
    })

    const askDownload = useDownloadStore((s) => s.ask)
    const sensitiveFilterOf = useSensitiveFilterOf()

    const actions: TagActions = {
        hrefOf: (path) => hrefFor(viewRoot(path)),
        // Plain click makes this tag the view root (replaces any compound filter), exiting hierarchies.
        pick: (path) => {
            refreshTags()
            update(viewRoot(path))
        },
        quickToggleInclude: (path) => {
            const {included} = stateOf(path)
            if (included) actions.remove(path)
            else actions.toggleInclude(path)
        },
        toggleInclude: (path) => {
            refreshTags()
            if (stateOf(path).included) return actions.remove(path)
            update({
                include: [...new Set([...params.include, path])],
                exclude: without(params.exclude, path),
            })
        },
        toggleExclude: (path) => {
            refreshTags()
            if (params.exclude.includes(path)) return actions.remove(path)
            update({
                tag: params.tag === path ? null : params.tag,
                exclude: [...new Set([...params.exclude, path])],
                include: without(params.include, path),
            })
        },
        remove: (path) => {
            refreshTags()
            update({
                tag: params.tag === path ? null : params.tag,
                include: without(params.include, path),
                exclude: without(params.exclude, path),
            })
        },
        edit: (path) => setEditTarget(path),
        download: ({path, name}) => askDownload(name, selectionDownload({
            query: {kind: 'flat', include_tags: [path], sensitive: sensitiveFilterOf(path)},
        })),
        newChild: (path) => setNewTagParent(path),
        setOrder: (path, order) => {
            const key = path ?? ''
            const prev = metaByPath.get(key)?.children_order ?? 'manual'
            // Most pictures first is the natural read of a count; leaving it goes back to ascending.
            const flip = order === prev ? {} : order === 'count' ? {children_order_desc: true}
                : prev === 'count' ? {children_order_desc: false} : {}
            write({tag_path: key, children_order: order, ...flip})
            if (order !== 'manual' && reorderUnder === key) setReorderUnder(null)
        },
        setOrderDesc: (path, desc) => {
            const key = path ?? ''
            write({tag_path: key, children_order_desc: desc})
            // Dragging along a list that just reversed would move rows the wrong way.
            if (reorderUnder === key) setReorderUnder(null)
        },
        // Moving a row under a parent sorted by anything but ascending `manual` is meaningless, so
        // entering reorder mode switches it and says so (§7).
        reorder: (path) => {
            const key = path ?? ''
            if (reorderUnder === key) return setReorderUnder(null)
            const meta = metaByPath.get(key)
            const order = meta?.children_order ?? 'manual'
            const desc = meta?.children_order_desc ?? false
            if (order !== 'manual' || desc) {
                write({tag_path: key, children_order: 'manual', children_order_desc: false})
                toast.info('Subtags now sort manually')
            }
            // Start from an explicitly numbered list, or the first move down is a no-op — an unset
            // `sort_index` sorts last, so the one row that gains an index jumps to the front.
            for (const w of initialOrderWrites(childrenOf(key), desc)) write(w)
            setReorderUnder(key)
        },
        share: (path) => setShareTag(path),
        publicShare: (path) => setPublicShareTag(path),
        move: (siblings, index, delta) => {
            const to = index + delta
            if (to < 0 || to >= siblings.length) return
            for (const w of reorderWrites(siblings, index, to)) write(w)
        },
        drop: (target) => {
            if (!drag.selection) return
            const payload: TagDrop = {
                selection: drag.selection,
                count: drag.count,
                sourceTag: drag.sourceTag,
                targetTag: target.path,
                targetName: target.name,
                sourceName: drag.sourceTag ? nameOf(drag.sourceTag) : null,
            }
            drag.end()
            // A single photo onto a non-sibling tag is assigned silently; everything else confirms.
            const silent =
                payload.count === 1 &&
                !(payload.sourceTag && areSiblings(payload.sourceTag, payload.targetTag))
            if (!silent) return setDrop(payload)
            edit.mutate(
                {selection: payload.selection, add_tags: [payload.targetTag]},
                {
                    onSuccess: () =>
                        toast.success(`Added to ${payload.targetName}`, undoAction(payload, null, edit)),
                    onError: (e) => toast.error(apiErrorMessage(e)),
                },
            )
        },
    }

    const rootCollisions = useMemo(() => collidingNames(tree), [tree])
    const noFilter = !params.tag && !params.include.length && !params.exclude.length
    const reorderName = reorderUnder ? nameOf(reorderUnder) : 'top-level tags'
    const rootMeta = metaByPath.get('')
    const rootOrder = rootMeta?.children_order ?? 'manual'
    const rootDesc = rootMeta?.children_order_desc ?? false

    return (
        <div className="flex h-full flex-col">
            <GalleryLink
                patch={viewRoot(null)}
                className={cn(
                    'mx-2 mt-2 flex items-center gap-2 rounded-md px-2 py-1.5 text-sm font-medium',
                    noFilter ? 'bg-primary/10 text-primary' : 'text-muted-foreground hover:bg-muted',
                )}
            >
                <Images className="h-4 w-4"/>
                All photos
            </GalleryLink>

            <div className="mx-2 mt-1 flex items-center justify-between text-[11px] text-muted-foreground">
                <button className="flex items-center gap-1 rounded px-1 py-0.5 hover:bg-muted hover:text-foreground"
                        onClick={() => actions.newChild(null)}>
                    <Plus className="h-3 w-3"/>
                    New tag
                </button>
                {reorderUnder === null && (
                    <DropdownMenu>
                        <DropdownMenuTrigger
                            className="flex items-center gap-1 rounded px-1 py-0.5 hover:bg-muted hover:text-foreground">
                            {rootDesc ? <ArrowDown className="h-3 w-3"/> : <ArrowUp className="h-3 w-3"/>}
                            {ORDERS.find((o) => o.value === rootOrder)?.label ?? 'Order'}
                        </DropdownMenuTrigger>
                        <DropdownMenuContent align="end" className="w-44">
                            <OrderChoices path={null} current={rootOrder} desc={rootDesc} actions={actions}/>
                            <DropdownMenuSeparator/>
                            <SubtagDisplayChoices path="" meta={rootMeta}/>
                        </DropdownMenuContent>
                    </DropdownMenu>
                )}
            </div>

            {/* Reorder mode is entered from a node's `…` menu, which is not where anyone looks to
                leave it — so it gets one unmissable exit that covers every level. */}
            {reorderUnder !== null && (
                <div className="mx-2 mt-1 flex items-center gap-2 rounded-md border border-primary/40 bg-primary/10 px-2 py-1 text-[11px] text-primary">
                    <ArrowDownUp className="h-3 w-3 shrink-0"/>
                    <span className="min-w-0 truncate">Reordering {reorderName}</span>
                    <button
                        className="ml-auto flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 font-medium hover:bg-primary/15"
                        onClick={() => actions.reorder(reorderUnder || null)}
                    >
                        <Check className="h-3 w-3"/>
                        Done
                    </button>
                </div>
            )}

            <div className="mt-1 flex-1 overflow-y-auto px-1 pb-2">
                {isPending && (
                    <div className="flex items-center justify-center py-6 text-muted-foreground">
                        <Loader2 className="h-4 w-4 animate-spin"/>
                    </div>
                )}
                {isError && <p className="px-3 py-4 text-xs text-muted-foreground">{apiErrorMessage(error)}</p>}
                {!isPending && !isError && tree.length === 0 && (
                    <p className="px-3 py-4 text-xs text-muted-foreground">No tags yet.</p>
                )}
                {tree.map((node, i) => (
                    <TreeRow
                        key={node.path}
                        node={node}
                        parentMeta={rootMeta}
                        siblings={tree}
                        index={i}
                        depth={0}
                        activeTag={params.tag}
                        activeRef={(el) => (activeRowRef.current = el)}
                        expanded={expanded}
                        toggle={toggle}
                        stateOf={stateOf}
                        actions={actions}
                        reorderUnder={reorderUnder}
                        shareInfo={shareIndex}
                        collisions={rootCollisions}
                        trash={trash}
                        inheritedColor={null}
                        activeColor={activeColor}
                    />
                ))}
            </div>

            {editTarget && (
                <EditTagDialog
                    tagPath={editTarget}
                    open={editTarget !== null}
                    onOpenChange={(o) => !o && setEditTarget(null)}
                />
            )}

            {newTagParent !== undefined && (
                <NewTagDialog
                    parentPath={newTagParent}
                    open
                    onOpenChange={(o) => !o && setNewTagParent(undefined)}
                />
            )}

            <TagDropDialog drop={drop} onClose={() => setDrop(null)}/>

            {/* Share a tag straight from its row menu — pre-fills the create-share tag. */}
            <CreateShareDialog
                open={shareTag !== null}
                onOpenChange={(o) => !o && setShareTag(null)}
                showTrigger={false}
                lockedTag={shareTag ?? undefined}
            />

            {/* Create a public share link straight from the tag row menu. */}
            <PublicShareDialog
                open={publicShareTag !== null}
                onOpenChange={(o) => !o && setPublicShareTag(null)}
                showTrigger={false}
                initialTag={publicShareTag ?? undefined}
            />
        </div>
    )
}
