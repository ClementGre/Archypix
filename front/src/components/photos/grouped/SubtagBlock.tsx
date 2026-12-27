// The collapsed subtag card (feature 35 §5): a tile carrying the cover, display name, count and date
// range, shaped by the parent's `children_shape`. The cover is the served one (explicit → group →
// most recent, feature 40 §12); a tag with none at all falls back to a tinted plate.

import {type DragEvent, useState} from 'react'
import {ArrowUpRight, ChevronRight, Hash} from 'lucide-react'
import {countsFor, effectiveDate, type TagNode, type TrashView} from '@/lib/tagTree'
import {cn, formatRange, TagPath} from '@/lib/utils'
import {useTagDragStore} from '@/stores/tagDrag'
import {GalleryLink} from '@/components/common/AppLink'
import {Tooltip, TooltipContent, TooltipTrigger} from '@/components/ui/tooltip'
import {ShapedCover} from '@/components/photos/CoverThumb'
import type {GalleryParamsPatch} from '@/hooks/useGalleryParams'
import type {TagTileShape} from '@/lib/types'


export function SubtagBlock({
                                node,
                                shape,
                                trash,
                                rowHeight,
                                onToggle,
                                openPatch,
                                onDrop,
                                /** Counts come from the unfiltered tag payload, so they would be wrong here (§5). */
                                hideCount,
                            }: {
    node: TagNode
    shape: TagTileShape
    trash: TrashView
    rowHeight: number
    onToggle: () => void
    /** Make this tag the view root — browsing *into* it rather than expanding it in place (the default). */
    openPatch: GalleryParamsPatch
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
            className="relative"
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
            <div
                className={cn(
                    'relative flex h-full w-full flex-col overflow-hidden text-left',
                    round ? 'items-center gap-1' : 'justify-end rounded-[3px] border bg-muted/60 hover:border-primary/60',
                    over && 'ring-2 ring-primary ring-inset',
                    dragging && !droppable && 'cursor-not-allowed opacity-50',
                )}
                style={accent && !round ? {borderColor: `${accent}80`} : undefined}
            >
                {/* The cover is the open target — on a rectangle it spans the whole tile, and the label strip
                    below it (stacked above) is the expand target. */}
                <Tooltip delayDuration={400}>
                    <TooltipTrigger asChild>
                        <GalleryLink
                            patch={openPatch}
                            draggable={false}
                            aria-label={`Open ${node.name}`}
                            className={cn(round
                                ? 'relative block aspect-square w-full shrink-0 overflow-hidden rounded-full border bg-muted/60 hover:border-primary/60'
                                : 'absolute inset-0')}
                            style={round && accent ? {borderColor: `${accent}80`} : undefined}
                        >
                            <ShapedCover node={node} shape={shape} className="absolute inset-0 h-full w-full"/>
                            {!round && <span className="absolute inset-0 bg-gradient-to-t from-black/75 via-black/25 to-transparent"/>}
                        </GalleryLink>
                    </TooltipTrigger>
                    <TooltipContent className="text-xs">{TagPath.toDisplay(node.path)}</TooltipContent>
                </Tooltip>
                <button
                    onClick={onToggle}
                    aria-expanded={false}
                    title="Expand here"
                    className={cn('relative flex w-full min-w-0 flex-col text-left',
                        round ? 'items-center' : 'p-2 hover:bg-black/40')}
                >
                    <span className={cn('flex w-full min-w-0 items-center gap-1 text-xs font-medium',
                        round ? 'justify-center' : 'text-white')}>
                        {accent ? (
                            <span className="h-2 w-2 shrink-0 rounded-full"
                                  style={{backgroundColor: accent}} aria-hidden/>
                        ) : (
                            <Hash className="h-3 w-3 shrink-0 opacity-70"/>
                        )}
                        <span className="truncate">{node.name}</span>
                        <ChevronRight className={cn('h-3.5 w-3.5 shrink-0', !round && 'ml-auto')}/>
                    </span>
                    <span className={cn('max-w-full truncate text-[10px]', round ? 'text-muted-foreground' : 'text-white/75')}>
                        {range}
                        {range && !hideCount && ' · '}
                        {!hideCount && `${counts.count}`}
                    </span>
                </button>
            </div>
        </li>
    )
}

/** The "open in its own view" affordance of the expanded header. */
export function OpenTagButton({openPatch, name}: { openPatch: GalleryParamsPatch; name: string }) {
    return (
        <Tooltip delayDuration={400}>
            <TooltipTrigger asChild>
                <GalleryLink
                    patch={openPatch}
                    aria-label={`Open ${name}`}
                    className="relative flex shrink-0 items-center justify-center rounded p-1 text-muted-foreground hover:bg-muted hover:text-foreground max-md:after:absolute max-md:after:-inset-x-1.5 max-md:after:-inset-y-[3px]"
                >
                    <ArrowUpRight className="h-3.5 w-3.5"/>
                </GalleryLink>
            </TooltipTrigger>
            <TooltipContent className="text-xs">Open in its own view</TooltipContent>
        </Tooltip>
    )
}
