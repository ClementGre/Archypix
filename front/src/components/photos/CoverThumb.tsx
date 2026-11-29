// A tag's cover photo by id (feature 34 §6). Thumbnails are stored in raw pixel orientation with
// `orientation` as a column, so a bare `<img>` renders sideways — the detail supplies it.

import {useQuery} from '@tanstack/react-query'
import {getPicture, getPictureUrl} from '@/api/pictures'
import {queryKeys} from '@/lib/constants'
import {cn} from '@/lib/utils'
import type {PictureVariant} from '@/lib/types'
import {OrientedFillImage, orientationTransform} from './OrientedImage'
import {VeilFill} from './SensitiveVeil'
import {useVeil} from '@/hooks/useSensitive'

/** Long edge of each thumbnail variant (worker `resize.rs`). */
const VARIANT_EDGE: [PictureVariant, number][] = [['small', 150], ['medium', 500], ['large', 1000]]
/** A focused crop needs at least this many source pixels across (feature 40 §12). */
const FOCUS_MIN_PX = 96

/** The focus widened to a square (rotation-invariant, so it covers any box once oriented), in raw
 *  pixels relative to the long edge, clamped inside the picture. */
function focusSquare(focus: number[], width: number, height: number) {
    const [x, y, w, h] = focus
    const long = Math.max(width, height)
    const side = Math.min(Math.max(w * width, h * height) * 1.3, width, height)
    const cx = (x + w / 2) * width
    const cy = (y + h / 2) * height
    const left = Math.min(Math.max(cx - side / 2, 0), width - side)
    const top = Math.min(Math.max(cy - side / 2, 0), height - side)
    return {left, top, side, ratio: side / long}
}

function variantFor(ratio: number | null): PictureVariant {
    if (ratio == null) return 'small'
    return VARIANT_EDGE.find(([, edge]) => ratio * edge >= FOCUS_MIN_PX)?.[0] ?? 'large'
}

/** Both queries are ordinary cached ones. A sensitive cover waits for its detail and is never
 *  presigned while veiled (feature 38); a `focus` crops to that box inside the orientation. */
export function OrientedCoverImage({pictureId, focus, alt = '', className}: {
    pictureId: string
    focus?: number[] | null
    alt?: string
    className?: string
}) {
    const {data: detail} = useQuery({
        queryKey: queryKeys.picture(pictureId),
        queryFn: () => getPicture(pictureId),
        staleTime: 5 * 60_000,
    })
    const veil = useVeil(pictureId, detail?.sensitive)
    const square = focus?.length === 4 && detail?.width && detail.height
        ? focusSquare(focus, detail.width, detail.height)
        : null
    const variant = variantFor(square?.ratio ?? null)
    const {data: url} = useQuery({
        queryKey: [...queryKeys.picture(pictureId), 'url', variant],
        queryFn: () => getPictureUrl(pictureId, variant),
        staleTime: 5 * 60_000,
        enabled: !!detail && veil === 'visible',
    })

    if (detail && veil !== 'visible') {
        return (
            <span className={cn('relative block overflow-hidden', className)}>
                <VeilFill veil={veil} blurhash={detail.blurhash} orientation={detail.orientation}
                          width={detail.width} height={detail.height}/>
            </span>
        )
    }
    if (!url?.url) return null
    if (!square || !detail?.width || !detail.height) {
        return (
            <span className={cn('relative block overflow-hidden', className)}>
                <OrientedFillImage src={url.url} alt={alt} orientation={detail?.orientation}/>
            </span>
        )
    }
    const {transform} = orientationTransform(detail.orientation)
    const pct = (v: number) => `${(v / square.side) * 100}%`
    return (
        <span className={cn('relative block overflow-hidden', className)}>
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
