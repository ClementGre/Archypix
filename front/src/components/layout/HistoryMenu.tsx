import {type KeyboardEvent, useRef} from 'react'
import {History, Redo2, Undo2} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Popover, PopoverContent, PopoverTrigger} from '@/components/ui/popover'
import {useShortcuts} from '@/hooks/useShortcuts'
import {matches, type ShortcutId, SHORTCUTS} from '@/lib/shortcuts'
import {cn} from '@/lib/utils'
import {nextRedo, nextUndo, redoLast, travelTo, undoLast, useHistoryStore} from '@/stores/history'

const time = new Intl.DateTimeFormat(undefined, {hour: '2-digit', minute: '2-digit'})

/** The session's messages, newest first; picking one undoes back to it or redoes up to it (feature 47 §3). */
export function HistoryMenu() {
    const {entries, open, setOpen} = useHistoryStore()
    const list = useRef<HTMLDivElement>(null)

    useShortcuts({
        undo: undoLast,
        redo: redoLast,
        history: () => {
            // Nothing outside the full-screen element shows.
            if (document.fullscreenElement) void document.exitFullscreen()
            setOpen(true)
        },
    })

    const rows = () => [...(list.current?.querySelectorAll('button') ?? [])]

    // The app's shortcuts rest while a popover is open: the ones of the history are handled here.
    const onKeyDown = (e: KeyboardEvent) => {
        const hit = (id: ShortcutId) => SHORTCUTS[id].keys.some((k) => matches(e.nativeEvent, k))
        const all = rows()
        const at = all.indexOf(document.activeElement as HTMLButtonElement)
        const to = {ArrowDown: Math.min(at + 1, all.length - 1), ArrowUp: Math.max(at - 1, 0), Home: 0, End: all.length - 1}[e.key]
        if (to !== undefined) all[to]?.focus()
        else if (hit('undo')) undoLast()
        else if (hit('redo')) redoLast()
        else if (hit('history')) setOpen(false)
        else return
        e.preventDefault()
    }

    return (
        <Popover open={open} onOpenChange={setOpen}>
            <PopoverTrigger className="transition-colors hover:text-foreground" title="History (H)" aria-label="History">
                <History className="h-3.5 w-3.5"/>
            </PopoverTrigger>
            <PopoverContent
                align="end"
                side="top"
                aria-label="History"
                className="flex max-h-96 w-80 flex-col overflow-hidden p-0"
                onKeyDown={onKeyDown}
                onOpenAutoFocus={(e) => {
                    const first = rows()[0]
                    if (!first) return
                    e.preventDefault()
                    first.focus()
                }}
            >
                <div className="flex shrink-0 items-center gap-1 border-b border-border py-1 pl-3 pr-1 text-sm font-medium">
                    <span className="flex-1">History</span>
                    <Button variant="ghost" size="sm" className="h-7 gap-1.5 px-2" disabled={!nextUndo(entries)} onClick={undoLast}>
                        <Undo2 className="h-3.5 w-3.5"/> Undo
                    </Button>
                    <Button variant="ghost" size="sm" className="h-7 gap-1.5 px-2" disabled={!nextRedo(entries)} onClick={redoLast}>
                        <Redo2 className="h-3.5 w-3.5"/> Redo
                    </Button>
                </div>
                <div ref={list} className="overflow-y-auto p-1">
                    {!entries.length && <p className="px-2 py-3 text-sm text-muted-foreground">Nothing yet.</p>}
                    {entries.map(({id, text, at, step, undone}) => (
                        <button
                            key={id}
                            aria-disabled={!step}
                            title={step && (undone ? 'Redo up to here' : 'Undo back to here')}
                            onClick={() => travelTo(id)}
                            className={cn(
                                'group flex w-full items-start gap-2 rounded px-2 py-1.5 text-left text-sm outline-none focus:bg-accent',
                                step ? 'hover:bg-accent' : 'cursor-default',
                            )}
                        >
                            <span className={cn('min-w-0 flex-1 break-words', undone && 'text-muted-foreground line-through')}>{text}</span>
                            {step && (
                                <span className="shrink-0 text-xs font-medium leading-5 text-primary opacity-0 group-hover:opacity-100 group-focus:opacity-100">
                                    {undone ? 'Redo' : 'Undo'}
                                </span>
                            )}
                            <span className="shrink-0 text-xs leading-5 tabular-nums text-muted-foreground">{time.format(at)}</span>
                        </button>
                    ))}
                </div>
            </PopoverContent>
        </Popover>
    )
}
