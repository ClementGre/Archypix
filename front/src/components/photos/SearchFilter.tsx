// Semantic search (feature 40 §13) as a grid-header filter: a button that expands into a query box,
// and the "more like this" reference chip. Writes the `q` / `sim` URL params via useGalleryParams.

import {type FormEvent, useRef, useState} from 'react'
import {Search, X} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {useGalleryParams} from '@/hooks/useGalleryParams'
import {useShortcuts} from '@/hooks/useShortcuts'
import {cn} from '@/lib/utils'
import {OrientedCoverImage} from './CoverThumb'

export function SearchFilter() {
    const {params, update} = useGalleryParams()
    const [open, setOpen] = useState(false)
    const search = (text: string | null) => update({semantic: text, similarTo: null, fix: null})
    const folded = !open && !params.semantic
    useShortcuts({
        search: (folded || !!params.similarTo) && (() => {
            if (params.similarTo) update({similarTo: null})
            setOpen(true)
        }),
    })

    if (params.similarTo) {
        return (
            <span className="flex h-8 items-center gap-1.5 rounded-md border border-primary/50 px-1 text-xs text-primary">
                <OrientedCoverImage pictureId={params.similarTo} className="h-6 w-6 rounded"/>
                <span className="hidden sm:inline">Like this picture</span>
                <button onClick={() => update({similarTo: null})} aria-label="Clear the reference picture"
                        className="rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground">
                    <X className="h-3.5 w-3.5"/>
                </button>
            </span>
        )
    }
    if (folded) {
        return (
            <Button variant="outline" size="sm" aria-label="Search" onClick={() => setOpen(true)}
                    className="gap-1.5 text-xs font-normal text-muted-foreground">
                <Search className="h-3.5 w-3.5"/>
                <span className="hidden sm:inline">Search</span>
            </Button>
        )
    }
    return <QueryInput initial={params.semantic ?? ''} onSubmit={search}
                       onClose={() => {
                           setOpen(false)
                           if (params.semantic) search(null)
                       }}/>
}

function QueryInput({initial, onSubmit, onClose}: {
    initial: string
    onSubmit: (text: string | null) => void
    onClose: () => void
}) {
    // Follows the URL text (back/forward), without remounting: the box keeps its focus.
    const [text, setText] = useState(initial)
    const [synced, setSynced] = useState(initial)
    if (initial !== synced) {
        setSynced(initial)
        setText(initial)
    }
    const input = useRef<HTMLInputElement>(null)
    useShortcuts({search: () => input.current?.select()})
    // Escape drops the edit; with no search running it also folds the box.
    const escape = (input: HTMLInputElement) => {
        if (!initial) return onClose()
        setText(initial)
        input.blur()
    }
    const submit = (e: FormEvent) => {
        e.preventDefault()
        const t = text.trim()
        if (t !== initial) onSubmit(t || null)
    }
    return (
        <form onSubmit={submit} className="relative w-64 max-w-full">
            <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground"/>
            <Input ref={input} value={text} onChange={(e) => setText(e.target.value)} maxLength={200} autoFocus={!initial}
                   onKeyDown={(e) => e.key === 'Escape' && escape(e.currentTarget)}
                   onBlur={() => !text.trim() && !initial && onClose()}
                   placeholder="A dog on a beach, une facture…"
                   className={cn('h-8 pl-8 pr-8 text-xs', initial && 'border-primary/50')}/>
            <button type="button" onClick={onClose} aria-label="Clear the search"
                    className="absolute right-1.5 top-1/2 -translate-y-1/2 rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground">
                <X className="h-3.5 w-3.5"/>
            </button>
        </form>
    )
}
