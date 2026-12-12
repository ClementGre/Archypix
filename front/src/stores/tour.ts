import {create} from 'zustand'

/** The guided tour's position (feature 41 §3.2); `null` when it is not running. Session only. */
interface TourState {
    step: number | null
    start: () => void
    go: (step: number) => void
    stop: () => void
}

export const useTourStore = create<TourState>((set) => ({
    step: null,
    start: () => set({step: 0}),
    go: (step) => set({step}),
    stop: () => set({step: null}),
}))
