import {useRef} from 'react'
import {useFixReference} from '@/stores/fixReference'
import {hasSelection, type SelectionScope, useSelectionStore} from '@/stores/selection'
import {useUIStore} from '@/stores/ui'
import {useShortcuts} from './useShortcuts'

/** The card one arrow key away from `from`: along the visual order, or the closest one of the next row. */
function neighbour(cards: HTMLElement[], from: number, key: string): HTMLElement | undefined {
    const by = key === 'ArrowLeft' || key === 'ArrowUp' ? -1 : 1
    if (key === 'ArrowLeft' || key === 'ArrowRight') return cards[from + by]
    const start = cards[from].getBoundingClientRect()
    const center = start.left + start.width / 2
    let best: { card: HTMLElement; top: number; gap: number } | undefined
    for (let i = from + by; cards[i]; i += by) {
        const {top, bottom, left, width} = cards[i].getBoundingClientRect()
        if (by > 0 ? top < start.bottom - 1 : bottom > start.top + 1) continue
        if (best && Math.abs(top - best.top) > 1) break
        const gap = Math.abs(left + width / 2 - center)
        if (!best || gap < best.gap) best = {card: cards[i], top, gap}
    }
    return best?.card
}

/** The selection and thumbnail-size shortcuts of a photo grid; `scope` is what "all" means there. */
export function useGridShortcuts(scope: SelectionScope) {
    const {selectAll, invert, clear} = useSelectionStore.getState()
    const resize = (by: 1 | -1) => () => {
        const ui = useUIStore.getState()
        ui.setRowHeight(ui.rowHeight + by * 20)
    }
    // While a reference photo is being picked, the selection is that reference.
    const onSelection = (run: () => void) => () => !useFixReference.getState().active && run()
    // Where the last arrow key led, while the selection is still the one it made: a photo can be shown
    // twice, and a range grows from its moving end.
    const cursor = useRef<{ card: HTMLElement; ids: string[] } | null>(null)
    const move = (e: KeyboardEvent) => {
        const {anchor, includeIds, select, selectTo} = useSelectionStore.getState()
        if (useFixReference.getState().active) return false
        const cards = [...document.querySelectorAll<HTMLElement>('[data-photo]')]
        const kept = cursor.current?.ids === includeIds ? cards.indexOf(cursor.current.card) : -1
        const from = kept !== -1 ? kept : cards.findIndex((c) => c.dataset.photo === anchor)
        // Nothing selected: ↑/↓ scroll the page, ←/→ start from the first photo on screen.
        const to = from !== -1 ? neighbour(cards, from, e.key)
            : /Up|Down/.test(e.key) ? undefined : cards.find((c) => c.getBoundingClientRect().top >= 0)
        if (!to) return false
        const id = to.dataset.photo!
        if (e.shiftKey) selectTo(id, [...new Set(cards.map((c) => c.dataset.photo!))])
        else select(id)
        cursor.current = {card: to, ids: useSelectionStore.getState().includeIds}
        to.scrollIntoView({block: 'nearest'})
    }
    useShortcuts({
        movePhoto: move,
        extendSelection: move,
        selectAll: onSelection(() => selectAll(scope)),
        invertSelection: onSelection(() => invert(scope)),
        clearSelection: () => hasSelection(useSelectionStore.getState()) && onSelection(clear)(),
        larger: resize(1),
        smaller: resize(-1),
    })
}
