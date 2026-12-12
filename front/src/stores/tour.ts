import {create} from 'zustand'

/** The guided tour's position (feature 41 §3.2); `null` when it is not running. Session only. */
interface TourState {
    step: number | null
    /** The user menu held open for a step whose anchor lives in it (the nav, on mobile). */
    userMenu: boolean
    start: () => void
    go: (step: number) => void
    stop: () => void
    setUserMenu: (open: boolean) => void
}

export const useTourStore = create<TourState>((set) => ({
    step: null,
    userMenu: false,
    start: () => set({step: 0}),
    go: (step) => set({step}),
    stop: () => set({step: null, userMenu: false}),
    setUserMenu: (userMenu) => set({userMenu}),
}))
