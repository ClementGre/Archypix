// The collapsed subtag card (feature 35 §5): a tile carrying the cover, display name, count and date
// range, shaped by the parent's `children_shape`. The cover is the served one (explicit → group →
// most recent, feature 40 §12); a tag with none at all falls back to a tinted plate.

import {type DragEvent, useState} from 'react'
import {ArrowUpRight, ChevronRight, Hash} from 'lucide-react'
import {countsFor, effectiveDate, type TagNode, TILE_WIDTH, type TrashView} from '@/lib/tagTree'
import {cn, formatRange, TagPath} from '@/lib/utils'
import {useTagDragStore} from '@/stores/tagDrag'
import {Tooltip, TooltipContent, TooltipTrigger} from '@/components/ui/tooltip'
import {OrientedCoverImage} from '@/components/photos/CoverThumb'
import type {TagTileShape} from '@/lib/types'

/** A tag's cover in a shape: a landscape tile fits the whole picture, the others crop around the focus. */
export function ShapedCover({node, shape, fit, className}: {
    node: TagNode
    shape: TagTileShape
    fit?: boolean
    className?: string
}) {
    if (!node.cover) return null
    return (
        <OrientedCoverImage pictureId={node.cover.picture_id} focus={node.cover.focus} alt={node.name} fit={fit}
                            aspect={shape === 'portrait' ? TILE_WIDTH.portrait : 1}
                            className={cn(shape === 'round' && 'rounded-full', className)}/>
    )
}


export function SubtagBlock({
                                node,
                                shape,
                                trash,
                                rowHeight,
                                onToggle,
                                onOpen,
                                onDrop,
                                /** Counts come from the unfiltered tag payload, so they would be wrong here (§5). */
                                hideCount,
                            }: {
    node: TagNode
    shape: TagTileShape
    trash: TrashView
    rowHeight: number
    onToggle: () => void
    /** Make this tag the view root — browsing *into* it rather than expanding it in place. */
    onOpen: () => void
    onDrop: (node: TagNode) => void
    hideCount: boolean
}) {
    const counts = countsFor(node, trash)
    const range = formatRange(effectiveDate(node, 'date_from', trash), effectiveDate(node, 'date_to', trash))
    const dragging = useTagDragStore((s) => s.selection !== null)
    const [over, setOver] = useState(false)
    // `SharedToMe.*` is structural — photos can never be dropped onto it (34 §9).
    const droppable = dragging && !TagPath.isProtected(node.path)
    const accent = node.meta?.color ?? undefined
    const round = shape === 'round'

    return (
        <li
            className="group/block relative"
            // Width comes from the grid track, so a short last row keeps the same tile size as a full
            // one — unlike photos, a tag has no aspect ratio, so blocks should read as a row of equals.
            style={round ? undefined : {height: rowHeight}}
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
                onDrop(node)
            }}
        >
            <Tooltip delayDuration={400}>
                <TooltipTrigger asChild>
                    <button
                        onClick={onToggle}
                        aria-expanded={false}
                        className={cn(
                            'relative flex h-full w-full flex-col overflow-hidden text-left',
                            round ? 'items-center gap-1' : 'justify-end rounded-[3px] border bg-muted/60 p-2 hover:border-primary/60',
                            over && 'ring-2 ring-primary ring-inset',
                            dragging && !droppable && 'cursor-not-allowed opacity-50',
                        )}
                        style={accent && !round ? {borderColor: `${accent}80`} : undefined}
                    >
                        {round ? (
                            <span className="relative block aspect-square w-full shrink-0 overflow-hidden rounded-full border bg-muted/60 hover:border-primary/60"
                                  style={accent ? {borderColor: `${accent}80`} : undefined}>
                                <ShapedCover node={node} shape={shape} className="absolute inset-0 h-full w-full"/>
                            </span>
                        ) : (
                            <>
                                <ShapedCover node={node} shape={shape} fit={shape === 'landscape'}
                                             className="absolute inset-0 h-full w-full"/>
                                <span className="absolute inset-0 bg-gradient-to-t from-black/75 via-black/25 to-transparent"/>
                            </>
                        )}
                        <span className={cn('relative flex w-full min-w-0 items-center gap-1 text-xs font-medium',
                            round ? 'justify-center' : 'text-white')}>
                            {accent ? (
                                <span className="h-2 w-2 shrink-0 rounded-full"
                                      style={{backgroundColor: accent}} aria-hidden/>
                            ) : (
                                <Hash className="h-3 w-3 shrink-0 opacity-70"/>
                            )}
                            <span className="truncate">{node.name}</span>
                            {!round && <ChevronRight className="ml-auto h-3.5 w-3.5 shrink-0"/>}
                        </span>
                        <span className={cn('relative max-w-full truncate text-[10px]', round ? 'text-muted-foreground' : 'text-white/75')}>
                            {range}
                            {range && !hideCount && ' · '}
                            {!hideCount && `${counts.count}`}
                        </span>
                    </button>
                </TooltipTrigger>
                <TooltipContent className="text-xs">{TagPath.toDisplay(node.path)}</TooltipContent>
            </Tooltip>
            {/* Expanding keeps you here; this browses *into* the tag, making it the view root. */}
            <OpenTagButton onOpen={onOpen} name={node.name}/>
        </li>
    )
}

/** The "open in its own view" affordance, shared by the collapsed tile and the expanded header. */
export function OpenTagButton({onOpen, name, inline, className}: {
    onOpen: () => void
    name: string
    /** Sits in a header row rather than floating over a cover: in flow, centred, always visible. */
    inline?: boolean
    className?: string
}) {
    return (
        <Tooltip delayDuration={400}>
            <TooltipTrigger asChild>
                <button
                    onClick={(e) => {
                        e.stopPropagation()
                        onOpen()
                    }}
                    aria-label={`Open ${name}`}
                    className={cn(
                        'flex items-center justify-center rounded p-1 transition-opacity',
                        inline
                            ? 'shrink-0 text-muted-foreground hover:bg-muted hover:text-foreground'
                            : 'absolute right-1 top-1 bg-black/45 text-white/90 opacity-0 hover:bg-black/70 focus-visible:opacity-100 group-hover/block:opacity-100 max-md:opacity-100',
                        className,
                    )}
                >
                    <ArrowUpRight className="h-3.5 w-3.5"/>
                </button>
            </TooltipTrigger>
            <TooltipContent className="text-xs">Open in its own view</TooltipContent>
        </Tooltip>
    )
}
