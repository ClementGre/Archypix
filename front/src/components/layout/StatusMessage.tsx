import {cn} from '@/lib/utils'
import {travelTo, useHistoryStore} from '@/stores/history'

/** In a status bar: in the middle of its free space, or over the bar on a narrow window. */
const IN_BAR = 'h-6 min-w-0 max-lg:absolute max-lg:inset-x-1 max-lg:top-0.5 max-lg:z-10 max-lg:justify-center lg:h-5'

/** The message of the moment and its Undo (feature 47 §2). */
export function StatusMessage({className}: { className?: string }) {
    const entry = useHistoryStore((s) => s.entries.find((e) => e.id === s.shownId))
    return (
        <div aria-live="polite" className="contents">
            {entry && (
                <div
                    className={cn('flex items-center gap-2 whitespace-nowrap rounded-full bg-emerald-200 px-3 font-medium text-emerald-950 dark:bg-emerald-400', className ?? IN_BAR)}
                    onClick={(e) => e.stopPropagation()}
                >
                    <span className="min-w-0 truncate" title={entry.text}>{entry.undone ? `Undone: ${entry.text}` : entry.text}</span>
                    {entry.step && (
                        <button className="shrink-0 font-bold underline underline-offset-2 hover:no-underline" onClick={() => travelTo(entry.id)}>
                            {entry.undone ? 'Redo' : 'Undo'}
                        </button>
                    )}
                </div>
            )}
            {/* Balances the growing item on its left, which centres the message. */}
            {entry && !className && <div className="flex-1 max-lg:hidden"/>}
        </div>
    )
}
