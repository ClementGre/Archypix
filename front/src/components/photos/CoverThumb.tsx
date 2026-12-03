// A tag's cover photo by id (feature 34 §6). Thumbnails are stored in raw pixel orientation with
// `orientation` as a column, so a bare `<img>` renders sideways — the detail supplies it.

import {useLayoutEffect, useRef, useState} from 'react'
import {useQuery} from '@tanstack/react-query'
import {getPicture, getPictureUrl} from '@/api/pictures'
import {queryKeys} from '@/lib/constants'
import {cn} from '@/lib/utils'
import type {PictureDetail, PictureVariant, TagTileShape} from '@/lib/types'
import type {TagNode} from '@/lib/tagTree'
import {OrientedContainImage, OrientedFillImage, orientationTransform} from './OrientedImage'
import {VeilFill} from './SensitiveVeil'
import {useVeil} from '@/hooks/useSensitive'
import {useInView} from '@/hooks/useInView'

/** What drawing a cover needs; the tag payload carries it (34 §3.5), sparing a picture query. */
export type CoverDetail = Pick<PictureDetail, 'width' | 'height' | 'orientation' | 'blurhash' | 'sensitive'>

/** Long edge of each thumbnail variant (worker `resize.rs`). */
const VARIANT_EDGE: [PictureVariant, number][] = [['small', 150], ['medium', 500], ['large', 1000]]
/** A focused crop needs at least this many source pixels across (feature 40 §12). */
const FOCUS_MIN_PX = 96

/** The focus widened to a square (rotation-invariant, so it covers any box once oriented), in raw
 *  pixels relative to the long edge, clamped inside the picture. A non-square box shows only the
 *  square's middle along its short side, so the square widens by the box's `aspect` to keep it in. */
function focusSquare(focus: number[], width: number, height: number, aspect: number) {
    const [x, y, w, h] = focus
    const long = Math.max(width, height)
    const fill = Math.min(aspect, 1 / aspect) || 1
    const side = Math.min(Math.max(w * width, h * height) * 1.3 / fill, width, height)
    const cx = (x + w / 2) * width
    const cy = (y + h / 2) * height
    const left = Math.min(Math.max(cx - side / 2, 0), width - side)
    const top = Math.min(Math.max(cy - side / 2, 0), height - side)
    return {left, top, side, ratio: side / long}
}

function variantFor(ratio: number | null, need: number): PictureVariant {
    if (ratio == null) return 'small'
    return VARIANT_EDGE.find(([, edge]) => ratio * edge >= need)?.[0] ?? 'large'
}

/** The box's width / height, kept current (a grid track stretches it). */
function useAspect(ref: React.RefObject<HTMLElement | null>, enabled: boolean): number {
    const [aspect, setAspect] = useState(1)
    useLayoutEffect(() => {
        const el = ref.current
        if (!el || !enabled) return
        const ro = new ResizeObserver(([e]) => {
            if (e && e.contentRect.height > 0) setAspect(e.contentRect.width / e.contentRect.height)
        })
        ro.observe(el)
        return () => ro.disconnect()
    }, [ref, enabled])
    return aspect
}

/** Both queries are ordinary cached ones, and wait until the box nears the viewport. A sensitive
 *  cover waits for its detail and is never presigned while veiled (feature 38); a `focus` crops to
 *  that box inside the orientation, unless `fit` shows the whole picture. */
export function OrientedCoverImage({pictureId, focus, alt = '', className, fit, known, thumb}: {
    pictureId: string
    focus?: number[] | null
    alt?: string
    className?: string
    fit?: boolean
    /** Served with the cover: no picture query. */
    known?: CoverDetail
    /** A thumbnail-size box: the smallest variant always does. */
    thumb?: boolean
}) {
    const ref = useRef<HTMLSpanElement>(null)
    const visible = useInView(ref, {once: true})
    const {data: fetched} = useQuery({
        queryKey: queryKeys.picture(pictureId),
        queryFn: () => getPicture(pictureId),
        staleTime: 5 * 60_000,
        enabled: visible && !known,
    })
    const detail: CoverDetail | undefined = known ?? fetched
    const veil = useVeil(pictureId, detail?.sensitive)
    const focused = !fit && focus?.length === 4
    const aspect = useAspect(ref, focused)
    const square = focused && detail?.width && detail.height
        ? focusSquare(focus, detail.width, detail.height, aspect)
        : null
    const variant = thumb ? 'small' : variantFor(square?.ratio ?? null, FOCUS_MIN_PX)
    const {data: url} = useQuery({
        queryKey: [...queryKeys.picture(pictureId), 'url', variant],
        queryFn: () => getPictureUrl(pictureId, variant),
        staleTime: 5 * 60_000,
        enabled: visible && !!detail && veil === 'visible',
    })

    if (detail && veil !== 'visible') {
        return (
            <span ref={ref} className={cn('relative block overflow-hidden', className)}>
                <VeilFill veil={veil} blurhash={detail.blurhash} orientation={detail.orientation}
                          width={detail.width} height={detail.height}/>
            </span>
        )
    }
    if (!url?.url) return <span ref={ref} className={cn('relative block', className)}/>
    if (fit) {
        return (
            <span ref={ref} className={cn('relative block overflow-hidden', className)}>
                <OrientedContainImage src={url.url} alt={alt} orientation={detail?.orientation}
                                      width={detail?.width} height={detail?.height}/>
            </span>
        )
    }
    if (!square || !detail?.width || !detail.height) {
        return (
            <span ref={ref} className={cn('relative block overflow-hidden', className)}>
                <OrientedFillImage src={url.url} alt={alt} orientation={detail?.orientation}/>
            </span>
        )
    }
    const {transform} = orientationTransform(detail.orientation)
    const pct = (v: number) => `${(v / square.side) * 100}%`
    return (
        <span ref={ref} className={cn('relative block overflow-hidden', className)}>
            <span className="absolute left-1/2 top-1/2 aspect-square min-h-full min-w-full -translate-x-1/2 -translate-y-1/2 overflow-hidden">
                <span className="absolute inset-0" style={transform ? {transform} : undefined}>
                    <img
                        src={url.url}
                        alt={alt}
                        loading="lazy"
                        className="absolute max-h-none max-w-none"
                        style={{
                            left: `-${pct(square.left)}`,
                            top: `-${pct(square.top)}`,
                            width: pct(detail.width),
                            height: pct(detail.height),
                        }}
                    />
                </span>
            </span>
        </span>
    )
}

/** A tag's cover in its parent's `children_shape` (34 §3.5): a landscape tile fits the whole
 *  picture, every other box crops around the focus. */
export function ShapedCover({node, shape, fit, thumb, className}: {
    node: TagNode
    shape: TagTileShape
    fit?: boolean
    thumb?: boolean
    className?: string
}) {
    const c = node.cover
    if (!c) return null
    // Only a served cover carries its display fields; one just set by the client is fetched.
    const known = c.width != null ? {
        width: c.width, height: c.height ?? null, orientation: c.orientation ?? null,
        blurhash: c.blurhash ?? null, sensitive: c.sensitive ?? false,
    } : undefined
    return (
        <OrientedCoverImage pictureId={c.picture_id} focus={c.focus} alt={node.name} fit={fit} thumb={thumb}
                            known={known} className={cn(shape === 'round' && 'rounded-full', className)}/>
    )
}
