import {useLayoutEffect, useRef, useState} from 'react'

/** Whether `content`, laid out at its natural width even while hidden, fits in `room`. */
export function useFits() {
    const room = useRef<HTMLDivElement>(null)
    const content = useRef<HTMLSpanElement>(null)
    const [fits, setFits] = useState(false)
    useLayoutEffect(() => {
        const [outer, inner] = [room.current, content.current]
        if (!outer || !inner) return
        const measure = () => setFits(inner.offsetWidth <= outer.clientWidth)
        const observer = new ResizeObserver(measure)
        observer.observe(outer)
        observer.observe(inner)
        measure()
        return () => observer.disconnect()
    }, [])
    return {room, content, fits}
}
