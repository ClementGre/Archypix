import {type PointerEvent, useRef} from 'react'

const MIN_PX = 60

/** Touch swipe handlers (feature 41 §5.6): a mostly-horizontal or downward stroke past `MIN_PX`.
 *  Mouse and pen are ignored, and so is a stroke a child stopped (the zoomed lightbox pans). */
export function useSwipe({onLeft, onRight, onDown}: { onLeft?: () => void; onRight?: () => void; onDown?: () => void }) {
    const start = useRef<{ x: number; y: number } | null>(null)
    return {
        onPointerDown: (e: PointerEvent) => {
            start.current = e.pointerType === 'touch' ? {x: e.clientX, y: e.clientY} : null
        },
        onPointerUp: (e: PointerEvent) => {
            const s = start.current
            start.current = null
            if (!s) return
            const dx = e.clientX - s.x
            const dy = e.clientY - s.y
            if (Math.abs(dx) > MIN_PX && Math.abs(dx) > 2 * Math.abs(dy)) (dx < 0 ? onLeft : onRight)?.()
            else if (dy > MIN_PX && dy > 2 * Math.abs(dx)) onDown?.()
        },
        onPointerCancel: () => {
            start.current = null
        },
    }
}
