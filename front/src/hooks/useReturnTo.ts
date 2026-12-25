import {useLocation} from 'react-router-dom'

interface ReturnState {
    from?: { pathname: string; search?: string }
}

/** Where sign-in / registration goes back to, and the link state that hands it to the other form. */
export function useReturnTo(): { from: string; state: ReturnState | null } {
    const state = useLocation().state as ReturnState | null
    // The query survives too (e.g. `?received=` from the share sheet, feature 41 §5.4).
    return {from: state?.from ? state.from.pathname + (state.from.search ?? '') : '/', state}
}
