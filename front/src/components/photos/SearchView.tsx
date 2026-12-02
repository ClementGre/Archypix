// The `/search` view (feature 40 §13): the gallery workspace with a query box, ranked by
// `sort=semantic_near` over a text or a "more like this" picture. Filters come from the gallery.

import {type FormEvent, useMemo, useState} from 'react'
import axios from 'axios'
import {Search, X} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {apiErrorMessage} from '@/api/client'
import {useGalleryParams} from '@/hooks/useGalleryParams'
import {usePictures} from '@/hooks/usePictures'
import {OrientedCoverImage} from './CoverThumb'
import {FlatStream} from './grouped/FlatStream'
import {useGridVariant} from './grouped/PhotoCards'

export function SearchBar() {
    const {params, update} = useGalleryParams()
    return (
        <div className="flex items-center gap-2 border-b border-border px-3 py-2">
            {params.similarTo && (
                <span className="flex shrink-0 items-center gap-1.5 rounded-md border bg-muted/40 py-0.5 pl-0.5 pr-1 text-xs">
                    <OrientedCoverImage pictureId={params.similarTo} className="h-7 w-7 rounded"/>
                    Like this picture
                    <button onClick={() => update({similarTo: null})} aria-label="Clear the reference picture"
                            className="rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground">
                        <X className="h-3.5 w-3.5"/>
                    </button>
                </span>
            )}
            {/* Keyed on the URL text so back/forward resets the box. */}
            <QueryInput key={params.semantic ?? ''} initial={params.semantic ?? ''}
                        onSubmit={(text) => text !== (params.semantic ?? '')
                            && update({semantic: text || null, similarTo: text ? null : params.similarTo})}/>
        </div>
    )
}

function QueryInput({initial, onSubmit}: { initial: string; onSubmit: (text: string) => void }) {
    const [text, setText] = useState(initial)
    const submit = (e: FormEvent) => {
        e.preventDefault()
        onSubmit(text.trim())
    }
    return (
        <form onSubmit={submit} className="flex min-w-0 flex-1 items-center gap-2">
            <div className="relative min-w-0 flex-1">
                <Search className="pointer-events-none absolute left-2.5 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground"/>
                <Input value={text} onChange={(e) => setText(e.target.value)} maxLength={200} autoFocus
                       placeholder="Describe a picture, in any language: a dog on a beach, une facture…"
                       className="h-8 pl-8 text-sm"/>
            </div>
            <Button type="submit" size="sm" className="h-8">Search</Button>
        </form>
    )
}

export function SearchStream() {
    const {filters, params} = useGalleryParams()
    const variant = useGridVariant()
    const active = !!(params.semantic || params.similarTo)
    const q = usePictures(filters, {enabled: active, variant})
    // The reference ranks first (score ≈ 1); the search bar already shows it.
    const data = useMemo(
        () => q.data && params.similarTo
            ? {pages: q.data.pages.map((p) => ({...p, items: p.items.filter((i) => i.id !== params.similarTo)}))}
            : q.data,
        [q.data, params.similarTo],
    )

    if (!active) {
        return (
            <div className="flex h-full flex-col items-center justify-center gap-2 p-6 text-center text-sm text-muted-foreground">
                <Search className="h-8 w-8"/>
                <p>Search your pictures by what they show.</p>
                <p className="text-xs">Describe it above, or use <span className="font-medium">More like this</span> on a picture.
                    The gallery's filters apply; only analysed pictures are ranked.</p>
            </div>
        )
    }
    return <FlatStream sectionKey="search" query={{...q, data}} empty="No analysed picture matches these filters."
                       errorTitle="Search failed" describeError={searchError} dimmed={q.isPlaceholderData}/>
}

function searchError(e: unknown): string {
    const status = axios.isAxiosError(e) ? e.response?.status : undefined
    if (status === 503) return 'The text encoder is unavailable right now; try again in a moment.'
    if (status === 409) return 'This picture is not analysed yet; try again once its analysis is done.'
    if (status === 404) return 'This picture is in the trash or no longer yours.'
    return apiErrorMessage(e)
}
