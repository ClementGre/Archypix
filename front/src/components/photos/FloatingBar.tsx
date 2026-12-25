import type {ReactNode} from 'react'

/** Holds a pill floating over the grid, above the status bar below md; only the pill catches clicks. */
export function FloatingBar({children}: { children: ReactNode }) {
    return (
        <div className="pointer-events-none fixed inset-x-0 bottom-4 z-40 flex justify-center px-4 max-md:bottom-[calc(var(--statusbar-height)+env(safe-area-inset-bottom)+0.5rem)] max-md:px-2">
            {children}
        </div>
    )
}
